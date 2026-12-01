//! Magasin de groupes : un dossier par groupe sous `hearth/`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rand::Rng;

use super::{
    ever_members, insert_batch, io_err, json_files, json_line, parse_ops, read_bounded, read_json, sync_parent,
    unix_now, write_atomic, Group, GroupKey, GroupStore, StoreError, MAX_OPS_FILE_BYTES, MAX_PROPOSALS,
    PROPOSAL_TTL_SECS,
};
use crate::hearth::model::{replay, GroupId, Proposal, SignedOp, MAX_MEMBERS};
use crate::hearth::version::{SignedVersion, VersionGraph, MAX_VERSIONS};

impl GroupStore {
    /// Ouvre (et crée au besoin) le dossier racine.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_err(format!("création de {}", root.display())))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn group_dir(&self, id: &GroupId) -> PathBuf {
        self.root.join(id.to_hex())
    }

    /// Groupes présents sur le disque (par identifiant croissant).
    pub fn list(&self) -> Result<Vec<GroupId>, StoreError> {
        let rd = fs::read_dir(&self.root).map_err(io_err(format!("lecture de {}", self.root.display())))?;
        let mut ids: Vec<GroupId> = rd
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().to_str().and_then(GroupId::from_hex))
            .collect();
        ids.sort();
        Ok(ids)
    }

    pub fn exists(&self, id: &GroupId) -> bool {
        self.group_dir(id).join("ops.jsonl").is_file()
    }

    /// Crée un groupe à partir de son opération `Create`.
    pub fn create(&self, create: &SignedOp, key: GroupKey) -> Result<Group, StoreError> {
        self.import(std::slice::from_ref(create), key)
    }

    /// Crée un groupe à partir d'une chaîne reçue (invitation) : la chaîne est rejouée et vérifiée en entier. Le
    /// dossier apparaît d'un coup (construit à côté puis renommé) : jamais de groupe à moitié écrit.
    pub fn import(&self, ops: &[SignedOp], key: GroupKey) -> Result<Group, StoreError> {
        let state = replay(ops)?;
        let ever = ever_members(ops)?;
        let dest = self.group_dir(&state.id);
        if dest.exists() {
            return Err(StoreError::AlreadyExists);
        }
        let tmp =
            self.root.join(format!(".creating-{:016x}", rand::rand_core::UnwrapErr(rand::rngs::SysRng).next_u64()));
        let build = || -> Result<(), StoreError> {
            fs::create_dir_all(tmp.join("versions")).map_err(io_err("création du groupe"))?;
            fs::create_dir_all(tmp.join("proposals")).map_err(io_err("création du groupe"))?;
            let mut data = Vec::new();
            for op in ops {
                data.extend(json_line(op));
            }
            write_atomic(&tmp.join("ops.jsonl"), &data, false).map_err(io_err("écriture de ops.jsonl"))?;
            write_atomic(&tmp.join("group.key"), key.as_bytes(), true).map_err(io_err("écriture de group.key"))?;
            fs::rename(&tmp, &dest).map_err(io_err("création du groupe"))?;
            sync_parent(&dest).map_err(io_err("création du groupe"))
        };
        if let Err(e) = build() {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        Ok(Group {
            dir: dest,
            state,
            ops: ops.to_vec(),
            ever,
            graph: VersionGraph::new(),
            key,
            proposals: BTreeMap::new(),
            proposal_times: BTreeMap::new(),
            propose_log: BTreeMap::new(),
            skipped: Vec::new(),
        })
    }

    /// Ouvre un groupe en revalidant tout son contenu.
    pub fn open_group(&self, id: &GroupId) -> Result<Group, StoreError> {
        let dir = self.group_dir(id);
        if !dir.join("ops.jsonl").is_file() {
            return Err(StoreError::NotFound);
        }
        let ops = parse_ops(&read_bounded(&dir.join("ops.jsonl"), MAX_OPS_FILE_BYTES)?)?;
        let state = replay(&ops).map_err(|e| StoreError::Corrupt(format!("chaîne d'opérations invalide : {e}")))?;
        if state.id != *id {
            return Err(StoreError::Corrupt("le dossier ne porte pas l'identifiant du groupe".into()));
        }
        let ever = ever_members(&ops)?;
        let key_bytes = read_bounded(&dir.join("group.key"), 32)?;
        let key = GroupKey::from_bytes(
            key_bytes.try_into().map_err(|_| StoreError::Corrupt("group.key doit faire 32 octets".into()))?,
        );

        let mut skipped = Vec::new();
        let mut batch = Vec::new();
        let versions_dir = dir.join("versions");
        for (path, name) in json_files(&versions_dir, MAX_VERSIONS)? {
            match read_json::<SignedVersion>(&path) {
                Ok(v) if format!("{}.json", v.id()) == name => batch.push(v),
                Ok(_) => skipped.push(format!("versions/{name} : nom de fichier différent de l'identifiant")),
                Err(e) => skipped.push(format!("versions/{name} : {e}")),
            }
        }
        // Ces versions ont toutes été validées à leur insertion : on admet les anciens membres sans condition.
        let mut loose = state.clone();
        loose.members = ever.clone();
        let mut graph = VersionGraph::new();
        // Les quotas ont pu évincer un ancêtre encore référencé : ses enfants restent des bases valables.
        graph.set_lenient_parents(true);
        let (_, report) = insert_batch(&mut graph, &loose, &loose, batch);
        graph.set_lenient_parents(false);
        skipped.extend(report.rejected.into_iter().map(|(id, why)| format!("version {id} : {why}")));

        let mut proposals = BTreeMap::new();
        let mut proposal_times = BTreeMap::new();
        let now = unix_now();
        for (path, name) in json_files(&dir.join("proposals"), MAX_PROPOSALS * 4)? {
            // Heure de réception : la date du fichier (une proposition illisible de date reste « reçue maintenant »).
            let received = fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(now, |d| d.as_secs());
            match read_json::<Proposal>(&path) {
                Ok(p)
                    if p.validate(&state).is_ok()
                        && format!("{}.json", hex::encode(p.id())) == name
                        && now.saturating_sub(received) <= PROPOSAL_TTL_SECS =>
                {
                    if proposals.len() < MAX_PROPOSALS {
                        proposal_times.insert(p.id(), received);
                        proposals.insert(p.id(), p);
                    }
                }
                // Périmée (la chaîne a avancé) ou illisible : retirée.
                _ => {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        Ok(Group {
            dir,
            state,
            ops,
            ever,
            graph,
            key,
            proposals,
            proposal_times,
            propose_log: BTreeMap::new(),
            skipped,
        })
    }

    /// Supprime un groupe et tout son contenu (monde, file d'envoi, serveur compris).
    pub fn delete(&self, id: &GroupId) -> Result<(), StoreError> {
        let dir = self.group_dir(id);
        if !dir.is_dir() {
            return Err(StoreError::NotFound);
        }
        fs::remove_dir_all(&dir).map_err(io_err(format!("suppression de {}", dir.display())))
    }
}
/// Nombre maximal de membres, rappelé ici pour les appelants qui bornent des listes de clés.
pub const MAX_GROUP_MEMBERS: usize = MAX_MEMBERS;
