//! Persistance et gestion de la file : ouverture, ajout, retrait, relecture des entrées.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rand::Rng;
use tokio::sync::Notify;

use super::types::io_err;
use super::{MemberFn, OthersFn, Outbox, OutboxEntry, OutboxError, MAX_ENTRIES, MAX_ENTRY_BYTES};
use crate::hearth::model::GroupId;
use crate::hearth::version::{BlobHash, SignedVersion, VersionId, VersionKind};
use crate::util::{lock, now_secs};

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("entree");
    let tmp =
        path.with_file_name(format!(".{name}.tmp-{:016x}", rand::rand_core::UnwrapErr(rand::rngs::SysRng).next_u64()));
    let run = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    };
    let r = run();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

impl Outbox {
    /// Ouvre (et crée au besoin) la file dans `dir` (`hearth/<groupe>/outbox/`) et relit les entrées. Les fichiers
    /// illisibles ou invalides sont écartés ([`Self::skipped`]) sans bloquer les autres.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, OutboxError> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(io_err(format!("création de {}", dir.display())))?;
        let mut entries = BTreeMap::new();
        let mut skipped = Vec::new();
        let rd = fs::read_dir(&dir).map_err(io_err(format!("lecture de {}", dir.display())))?;
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                // Temporaire d'une écriture interrompue.
                let _ = fs::remove_file(e.path());
                continue;
            }
            if !name.ends_with(".json") || !e.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            if entries.len() >= MAX_ENTRIES {
                skipped.push(format!("{name} : file pleine"));
                continue;
            }
            match Self::read_entry(&e.path()) {
                Ok(entry) if format!("{}.json", entry.id()) == name => {
                    entries.insert(entry.id(), entry);
                }
                Ok(_) => skipped.push(format!("{name} : nom de fichier différent de l'identifiant")),
                Err(why) => skipped.push(format!("{name} : {why}")),
            }
        }
        Ok(Self {
            dir,
            entries: Mutex::new(entries),
            others: Mutex::new(None),
            members: Mutex::new(None),
            drain_lock: tokio::sync::Mutex::new(()),
            wake: Notify::new(),
            skipped,
        })
    }

    fn read_entry(path: &Path) -> Result<OutboxEntry, String> {
        let meta = fs::metadata(path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_ENTRY_BYTES {
            return Err("fichier trop gros".into());
        }
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let entry: OutboxEntry = serde_json::from_slice(&bytes).map_err(|e| format!("JSON invalide : {e}"))?;
        check_version(&entry.version)?;
        Ok(entry)
    }

    /// Entrées écartées à l'ouverture (diagnostic).
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    pub(super) fn path_of(&self, id: &VersionId) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    pub(super) fn persist(&self, entry: &OutboxEntry) -> Result<(), OutboxError> {
        let data = serde_json::to_vec(entry).expect("sérialisation JSON de types simples");
        let path = self.path_of(&entry.id());
        write_atomic(&path, &data).map_err(io_err(format!("écriture de {}", path.display())))
    }

    /// Met une version en file. `Ok(false)` si elle y était déjà (rien ne change). Réveille la boucle d'envoi.
    ///
    /// **Regroupement** : un point de reprise remplace les points de reprise de sa lignée encore en file (on remonte
    /// les parents à travers les entrées du même groupe et on retire les `Checkpoint` rencontrés ; on s'arrête à
    /// la première `Session`, `Restore` ou version absente de la file, qui ne sont jamais retirées). Les membres
    /// rattrapent les en-têtes manquants auprès de nous (`unknown_parent`), et les blobs communs ne voyagent qu'une
    /// fois. Les collections retirées ne sont plus épinglées : le prochain ménage du magasin les libère.
    pub fn enqueue(&self, version: SignedVersion) -> Result<bool, OutboxError> {
        check_version(&version).map_err(OutboxError::Invalid)?;
        let entry = OutboxEntry {
            version,
            queued_at: now_secs(),
            delivered: BTreeSet::new(),
            stored: BTreeSet::new(),
            refused: BTreeMap::new(),
            failed: None,
            attempts: 0,
            last_error: None,
        };
        let id = entry.id();
        {
            let map = lock(&self.entries);
            if map.contains_key(&id) {
                return Ok(false);
            }
            if map.len() >= MAX_ENTRIES {
                return Err(OutboxError::Full);
            }
        }
        // Le fichier d'abord : une entrée qui n'est pas sur le disque n'existe pas.
        self.persist(&entry)?;
        let superseded = {
            let mut map = lock(&self.entries);
            let old = if entry.version.header.kind == VersionKind::Checkpoint {
                superseded_checkpoints(&map, &entry)
            } else {
                Vec::new()
            };
            for o in &old {
                map.remove(o);
            }
            map.insert(id, entry);
            old
        };
        for o in superseded {
            let _ = fs::remove_file(self.path_of(&o));
        }
        self.wake.notify_one();
        Ok(true)
    }

    /// Entrées en file, de la plus ancienne à la plus récente.
    pub fn pending(&self) -> Vec<OutboxEntry> {
        let mut v: Vec<OutboxEntry> = lock(&self.entries).values().cloned().collect();
        v.sort_by_key(|e| (e.queued_at, e.version.header.number, e.id()));
        v
    }

    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn contains(&self, id: &VersionId) -> bool {
        lock(&self.entries).contains_key(id)
    }

    /// Retire une entrée sans l'avoir remise (version abandonnée par l'utilisateur).
    pub fn remove(&self, id: &VersionId) -> Result<bool, OutboxError> {
        let existed = lock(&self.entries).remove(id).is_some();
        if existed {
            let path = self.path_of(id);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(format!("suppression de {}", path.display()))(e)),
            }
        }
        Ok(existed)
    }

    /// Collections des entrées en file : à ne pas libérer du magasin de blobs tant qu'elles y sont.
    pub fn pinned_collections(&self) -> Vec<(GroupId, BlobHash)> {
        lock(&self.entries).values().map(|e| (e.group_id(), e.collection())).collect()
    }

    /// Demande un passage immédiat à la boucle d'envoi (présence d'un membre changée, nouvelle entrée).
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Donne à la file le moyen de connaître le nombre d'autres membres d'un groupe (pour le quorum).
    pub fn set_others(&self, f: OthersFn) {
        *lock(&self.others) = Some(f);
    }

    /// Donne à la file le moyen de savoir si un accusé vient d'un membre encore dans le groupe.
    pub fn set_members(&self, f: MemberFn) {
        *lock(&self.members) = Some(f);
    }

    /// Accusés `Stored` de membres encore dans le groupe (sans la fonction de [`Self::set_members`], tous comptent).
    pub(super) fn live_stored(&self, entry: &OutboxEntry) -> usize {
        let f = lock(&self.members).clone();
        let group = entry.group_id();
        match f {
            Some(f) => entry.stored.iter().filter(|k| f(&group, k)).count(),
            None => entry.stored.len(),
        }
    }

    /// `(autres membres, accusés `Stored` requis)` : `min(2, autres)`, au moins 1. Sans fonction donnée par
    /// [`Self::set_others`], un seul autre membre est supposé.
    pub(super) fn counts(&self, group: &GroupId) -> (usize, usize) {
        let f = lock(&self.others).clone();
        let others = f.map_or(1, |f| f(group));
        (others, others.clamp(1, 2))
    }

    /// Remet à l'essai les entrées abandonnées (`failed`) et les refus : un destinataire a pu confirmer la version
    /// entre-temps (« Jouer »). À appeler au démarrage seulement, sinon une version refusée serait reproposée sans fin.
    pub fn retry_failed(&self) {
        let mut map = lock(&self.entries);
        for e in map.values_mut() {
            if e.failed.is_none() && e.refused.is_empty() {
                continue;
            }
            let before = e.clone();
            e.failed = None;
            e.refused.clear();
            if self.persist(e).is_err() {
                *e = before;
            }
        }
    }
}

/// Une version à mettre en file doit être bien formée et signée : le contenu des fichiers vient du disque.
fn check_version(v: &SignedVersion) -> Result<(), String> {
    v.header.validate().map_err(|e| e.to_string())?;
    if !v.verify() {
        return Err("signature invalide".into());
    }
    Ok(())
}

/// Points de reprise en file que `new` remplace : ses ancêtres, à travers les entrées du même groupe, tant que ce
/// sont des `Checkpoint`.
fn superseded_checkpoints(map: &BTreeMap<VersionId, OutboxEntry>, new: &OutboxEntry) -> Vec<VersionId> {
    let mut out = Vec::new();
    let mut cur = new.version.header.parent;
    while let Some(p) = cur {
        match map.get(&p) {
            Some(e)
                if e.group_id() == new.group_id()
                    && e.version.header.kind == VersionKind::Checkpoint
                    && !out.contains(&p) =>
            {
                out.push(p);
                cur = e.version.header.parent;
            }
            _ => break,
        }
    }
    out
}
