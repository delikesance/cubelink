//! Hearth : versions du monde et graphe des versions (voir `docs/hearth.md`, § 3.2).
//!
//! Logique pure. Une version est un instantané signé du monde : un en-tête ([`VersionHeader`]) qui désigne une
//! collection de blobs (empreinte BLAKE3, hexadécimal) et son parent. Ce module ne dépend pas d'iroh-blobs : la
//! collection n'est qu'une empreinte de 32 octets.
//!
//! # Identité et signature
//!
//! * encodage canonique de l'en-tête : JSON compact de la structure (ordre de champs fixe, hexadécimal minuscule),
//!   recalculé à partir de la valeur typée ;
//! * `VersionId = BLAKE3(encodage canonique de l'en-tête)` ;
//! * signature = ed25519 de [`VERSION_DOMAIN`] `||` encodage canonique de l'en-tête, par la clé `author`.
//!
//! # Règles du graphe ([`VersionGraph::insert`])
//!
//! * l'en-tête est bien formé, du bon groupe, signé par son auteur, et l'auteur est membre ;
//! * `epoch` ne dépasse pas l'époque courante du groupe ;
//! * sans parent : `number == 1` et `epoch == 0` (première version du groupe) ;
//! * avec parent : `number == parent.number + 1`, et soit `epoch == parent.epoch`, soit `epoch` est celle d'un
//!   `ContinueWithout` dont la base est ce parent ;
//! * parent inconnu : refusé (`ParentUnknown`, la synchro doit d'abord l'obtenir), sauf s'il s'agit de la base de
//!   l'époque (on la connaît par la chaîne d'opérations avant d'en avoir le contenu). Si la base arrive ensuite,
//!   les enfants dont le numéro ou l'époque ne collent pas sont retirés du graphe.
//!
//! # Têtes, fourches, branches mises de côté
//!
//! La **tête** est l'ensemble des versions de l'époque courante sans enfant (à défaut, la base de l'époque si on
//! la connaît). Une seule tête est l'état normal ; plusieurs : **fourche**. Les versions des époques précédentes
//! (par exemple celles de l'absent d'un `ContinueWithout`, postérieures à la base) restent stockées et
//! restaurables ([`VersionGraph::side_branches`]) mais ne sont jamais tête.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

use super::model::{
    decode_array, hex_bytes, is_hash_hex, sign_domain, verify_domain, GroupId, GroupState, HearthSigner, Sig,
};
use crate::presence::PeerKey;

/// Séparation de domaine des signatures de versions.
pub const VERSION_DOMAIN: &[u8] = b"cubelink/hearth/version/1";
/// Nombre maximal de versions gardées dans un graphe (borne la mémoire face à un membre bavard).
pub const MAX_VERSIONS: usize = 50_000;
/// Plafond de versions gardées par auteur : au-delà, les plus anciennes versions non protégées de cet auteur sont
/// évincées (voir [`VersionGraph::insert`]).
pub const MAX_VERSIONS_PER_AUTHOR: usize = 5_000;
/// Versions d'un même auteur par heure (date déclarée dans l'en-tête) : au-delà, même éviction.
pub const MAX_VERSIONS_PER_HOUR: usize = 30;
/// Taille totale maximale annoncée d'une version (1 Pio : au-delà, l'en-tête est faux).
pub const MAX_TOTAL_SIZE: u64 = 1 << 50;

/// Empreinte BLAKE3 d'un blob ou d'une collection iroh-blobs.
pub type BlobHash = [u8; 32];

/// Identifiant d'une version : BLAKE3 de l'encodage canonique de son en-tête.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VersionId(pub [u8; 32]);

impl VersionId {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Décode 64 caractères hexadécimaux.
    pub fn from_hex(s: &str) -> Option<Self> {
        decode_array::<32>(s).ok().map(Self)
    }
}

impl fmt::Display for VersionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for VersionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VersionId({})", &self.to_hex()[..12])
    }
}

impl Serialize for VersionId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for VersionId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let s = String::deserialize(d)?;
        decode_array::<32>(&s).map(Self).map_err(D::Error::custom)
    }
}

/// Nature d'une version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VersionKind {
    /// Fin d'une partie.
    Session,
    /// Point de reprise pendant une partie.
    Checkpoint,
    /// Nouvelle version dont le contenu est celui d'une ancienne (`from`) ; rien n'est supprimé.
    Restore { from: VersionId },
}

/// Position d'une version dans l'histoire du groupe, pour comparer « qui a le plus récent ».
/// L'ordre est celui de `(epoch, number)` : une époque plus récente l'emporte toujours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct VersionPoint {
    pub epoch: u64,
    pub number: u64,
}

/// En-tête d'une version du monde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionHeader {
    pub group_id: GroupId,
    /// 1 pour la première version ; `parent.number + 1` ensuite.
    pub number: u64,
    pub parent: Option<VersionId>,
    pub epoch: u64,
    #[serde(with = "hex_bytes")]
    pub author: PeerKey,
    /// Empreinte SHA-256 du manifeste du modpack avec lequel le monde a été joué (64 hexadécimaux minuscules).
    pub pack_hash: String,
    /// Secondes depuis l'epoch Unix (déclaratif : l'horloge de l'auteur).
    pub created_at: u64,
    /// Temps de jeu de la session, en secondes.
    pub played_secs: u64,
    pub kind: VersionKind,
    /// Collection de blobs du monde (`chemin relatif → blob`).
    #[serde(with = "hex_bytes")]
    pub collection: BlobHash,
    pub total_size: u64,
}

impl VersionHeader {
    /// Encodage canonique (voir l'en-tête du module).
    pub fn canonical(&self) -> Vec<u8> {
        // Chaînes, entiers et énumérations : la sérialisation ne peut pas échouer.
        serde_json::to_vec(self).expect("sérialisation JSON de types simples")
    }

    pub fn id(&self) -> VersionId {
        VersionId(*blake3::hash(&self.canonical()).as_bytes())
    }

    pub fn point(&self) -> VersionPoint {
        VersionPoint { epoch: self.epoch, number: self.number }
    }

    /// Cohérence interne de l'en-tête (le contenu vient d'un pair).
    pub fn validate(&self) -> Result<(), VersionError> {
        let bad = |m: &'static str| Err(VersionError::Invalid(m));
        match self.parent {
            None if self.number != 1 => return bad("une version sans parent porte le numéro 1"),
            None if self.epoch != 0 => return bad("une version sans parent est de l'époque 0"),
            Some(_) if self.number < 2 => return bad("numéro de version trop petit pour avoir un parent"),
            _ => {}
        }
        if !is_hash_hex(&self.pack_hash) {
            return bad("empreinte du modpack");
        }
        if self.total_size > MAX_TOTAL_SIZE {
            return bad("taille totale");
        }
        if let (VersionKind::Restore { from }, Some(parent)) = (self.kind, self.parent) {
            // Restaurer la version parent ne change rien : ce n'est pas une restauration.
            if from == parent {
                return bad("restauration de la version parente");
            }
        }
        if matches!(self.kind, VersionKind::Restore { .. }) && self.parent.is_none() {
            return bad("une restauration a un parent");
        }
        Ok(())
    }
}

/// En-tête signé par son auteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedVersion {
    pub header: VersionHeader,
    pub sig: Sig,
}

impl SignedVersion {
    /// Signe un en-tête. L'auteur déclaré doit être le signataire.
    pub fn sign(signer: &dyn HearthSigner, header: VersionHeader) -> Result<Self, VersionError> {
        if header.author != signer.peer_key() {
            return Err(VersionError::BadSignature);
        }
        header.validate()?;
        let sig = sign_domain(signer, VERSION_DOMAIN, &header.canonical());
        Ok(Self { header, sig })
    }

    pub fn id(&self) -> VersionId {
        self.header.id()
    }

    /// La signature est celle de `header.author` sur cet en-tête.
    pub fn verify(&self) -> bool {
        verify_domain(&self.header.author, VERSION_DOMAIN, &self.header.canonical(), &self.sig)
    }
}

/// Erreurs d'insertion dans le graphe (messages affichables).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VersionError {
    #[error("en-tête de version invalide : {0}")]
    Invalid(&'static str),
    #[error("signature de version invalide")]
    BadSignature,
    #[error("version d'un autre groupe")]
    WrongGroup,
    #[error("l'auteur de la version n'est pas membre du groupe")]
    NotMember,
    #[error("version d'une époque inconnue (époque {version}, groupe à l'époque {current})")]
    FutureEpoch { version: u64, current: u64 },
    #[error("version parente inconnue : {0}")]
    ParentUnknown(VersionId),
    #[error("numéro de version {got} au lieu de {expected}")]
    BadNumber { expected: u64, got: u64 },
    #[error("l'époque de la version ne suit pas celle de son parent")]
    BadEpoch,
    #[error("le contenu d'une restauration ne correspond pas à la version restaurée")]
    RestoreMismatch,
    #[error("trop de versions dans le graphe")]
    TooManyVersions,
}

/// Résultat d'une insertion réussie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// Nouvelle version.
    New,
    /// Déjà dans le graphe (même identifiant) : rien n'a changé.
    AlreadyKnown,
}

/// Branche mise de côté : une pointe d'une époque révolue qui n'est pas la tête.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBranch {
    pub tip: VersionId,
    pub author: PeerKey,
    pub number: u64,
    pub epoch: u64,
    /// Dernier ancêtre commun avec la tête courante (`None` s'il n'y a pas de tête unique ou de point commun).
    pub fork_point: Option<VersionId>,
}

/// Graphe des versions connues d'un groupe, sans doublon, validé à l'insertion.
#[derive(Debug, Default, Clone)]
pub struct VersionGraph {
    versions: BTreeMap<VersionId, SignedVersion>,
    /// Enfants par parent, y compris pour un parent encore inconnu (la base d'une époque).
    children: BTreeMap<VersionId, BTreeSet<VersionId>>,
    /// Versions évincées par les quotas depuis le dernier [`VersionGraph::take_evicted`] (le magasin efface leurs fichiers).
    evicted: Vec<VersionId>,
    /// Rechargement depuis le disque : une version dont le parent a été évincé par un quota est acceptée comme base.
    lenient_parents: bool,
}

impl VersionGraph {
    /// Admet (ou non) les versions dont le parent est absent. Réservé au rechargement du disque : les quotas
    /// évincent des ancêtres encore référencés, leurs enfants restent des bases valables.
    pub fn set_lenient_parents(&mut self, on: bool) {
        self.lenient_parents = on;
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.versions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.versions.is_empty()
    }

    pub fn contains(&self, id: &VersionId) -> bool {
        self.versions.contains_key(id)
    }

    pub fn get(&self, id: &VersionId) -> Option<&SignedVersion> {
        self.versions.get(id)
    }

    /// Toutes les versions, par identifiant croissant.
    pub fn iter(&self) -> impl Iterator<Item = (&VersionId, &SignedVersion)> {
        self.versions.iter()
    }

    /// Enfants connus d'une version (identifiants croissants).
    pub fn children_of(&self, id: &VersionId) -> Vec<VersionId> {
        self.children.get(id).map(|c| c.iter().copied().collect()).unwrap_or_default()
    }

    fn has_children(&self, id: &VersionId) -> bool {
        self.children.get(id).is_some_and(|c| !c.is_empty())
    }

    /// Insère une version après l'avoir validée contre l'état du groupe (voir les règles en tête de module).
    pub fn insert(&mut self, state: &GroupState, version: SignedVersion) -> Result<Inserted, VersionError> {
        let h = &version.header;
        h.validate()?;
        if h.group_id != state.id {
            return Err(VersionError::WrongGroup);
        }
        let id = h.id();
        if self.versions.contains_key(&id) {
            return Ok(Inserted::AlreadyKnown);
        }
        if !state.is_member(&h.author) {
            return Err(VersionError::NotMember);
        }
        if h.epoch > state.epoch {
            return Err(VersionError::FutureEpoch { version: h.epoch, current: state.epoch });
        }
        if !version.verify() {
            return Err(VersionError::BadSignature);
        }
        self.check_lineage(state, h)?;
        if let VersionKind::Restore { from } = h.kind {
            if let Some(src) = self.versions.get(&from) {
                if src.header.collection != h.collection || src.header.total_size != h.total_size {
                    return Err(VersionError::RestoreMismatch);
                }
            }
        }
        // Quotas par auteur : on évince les plus anciennes versions non protégées de l'auteur plutôt que de refuser.
        let author = h.author;
        let (total, in_window) = self.author_counts(&author, h.created_at);
        let mut over = (total + 1).saturating_sub(MAX_VERSIONS_PER_AUTHOR);
        if in_window >= MAX_VERSIONS_PER_HOUR {
            over = over.max(1);
        }
        if over > 0 && self.evict_oldest_unprotected(&author, over) < over {
            return Err(VersionError::TooManyVersions);
        }
        if self.versions.len() >= MAX_VERSIONS {
            return Err(VersionError::TooManyVersions);
        }

        let parent = h.parent;
        let header = h.clone();
        self.versions.insert(id, version);
        if let Some(p) = parent {
            self.children.entry(p).or_default().insert(id);
        }
        self.prune_inconsistent_children(&id, &header);
        Ok(Inserted::New)
    }

    /// `(versions de l'auteur, versions de l'auteur datées dans l'heure autour de `at`)`.
    fn author_counts(&self, author: &PeerKey, at: u64) -> (usize, usize) {
        let mut total = 0;
        let mut window = 0;
        for v in self.versions.values().filter(|v| v.header.author == *author) {
            total += 1;
            if v.header.created_at.abs_diff(at) < 3600 {
                window += 1;
            }
        }
        (total, window)
    }

    /// Versions protégées de l'éviction : toute pointe (version sans enfant) et ses ancêtres jusqu'au dernier point
    /// de reprise inclus (ou la racine).
    fn protected_set(&self) -> BTreeSet<VersionId> {
        let mut keep = BTreeSet::new();
        for (id, _) in self.versions.iter().filter(|(id, _)| !self.has_children(id)) {
            let mut cur = Some(*id);
            while let Some(c) = cur {
                let Some(v) = self.versions.get(&c) else { break };
                if !keep.insert(c) {
                    break;
                }
                if v.header.kind == VersionKind::Checkpoint {
                    break;
                }
                cur = v.header.parent;
            }
        }
        keep
    }

    /// Retire jusqu'à `n` versions de `author`, les plus anciennes d'abord (époque, numéro), hors versions
    /// protégées. Renvoie le nombre retiré. Les enfants d'une version retirée gardent leur parent (désormais inconnu).
    fn evict_oldest_unprotected(&mut self, author: &PeerKey, n: usize) -> usize {
        let keep = self.protected_set();
        let mut cands: Vec<(u64, u64, VersionId)> = self
            .versions
            .iter()
            .filter(|(id, v)| v.header.author == *author && !keep.contains(id))
            .map(|(id, v)| (v.header.epoch, v.header.number, *id))
            .collect();
        cands.sort();
        let mut done = 0;
        for (_, _, id) in cands.into_iter().take(n) {
            if let Some(v) = self.versions.remove(&id) {
                if let Some(set) = v.header.parent.and_then(|p| self.children.get_mut(&p)) {
                    set.remove(&id);
                }
                self.children.remove(&id);
                self.evicted.push(id);
                done += 1;
            }
        }
        done
    }

    /// Versions évincées par les quotas depuis le dernier appel.
    pub fn take_evicted(&mut self) -> Vec<VersionId> {
        std::mem::take(&mut self.evicted)
    }

    fn check_lineage(&self, state: &GroupState, h: &VersionHeader) -> Result<(), VersionError> {
        let Some(pid) = h.parent else {
            // `validate` impose déjà numéro 1 et époque 0 sans parent.
            return Ok(());
        };
        match self.versions.get(&pid) {
            Some(p) => {
                let p = &p.header;
                if h.number != p.number + 1 {
                    return Err(VersionError::BadNumber { expected: p.number + 1, got: h.number });
                }
                let same_epoch = h.epoch == p.epoch;
                let epoch_start = h.epoch > p.epoch && state.base_for_epoch(h.epoch) == Some(pid);
                if same_epoch || epoch_start {
                    Ok(())
                } else {
                    Err(VersionError::BadEpoch)
                }
            }
            None if self.lenient_parents => Ok(()),
            None if h.epoch > 0 && state.base_for_epoch(h.epoch) == Some(pid) => Ok(()),
            None => Err(VersionError::ParentUnknown(pid)),
        }
    }

    /// Une base arrivée après ses enfants : retire ceux qui ne collent pas (et leurs descendants).
    fn prune_inconsistent_children(&mut self, id: &VersionId, parent: &VersionHeader) {
        let bad: Vec<VersionId> = self
            .children_of(id)
            .into_iter()
            .filter(|c| {
                self.versions
                    .get(c)
                    .is_some_and(|c| c.header.number != parent.number + 1 || c.header.epoch < parent.epoch)
            })
            .collect();
        for c in bad {
            tracing::warn!(version = %c, "version écartée : incohérente avec son parent arrivé après elle");
            self.remove_subtree(&c);
        }
    }

    fn remove_subtree(&mut self, root: &VersionId) {
        let mut stack = vec![*root];
        while let Some(id) = stack.pop() {
            stack.extend(self.children_of(&id));
            self.children.remove(&id);
            if let Some(v) = self.versions.remove(&id) {
                if let Some(p) = v.header.parent {
                    if let Some(set) = self.children.get_mut(&p) {
                        set.remove(&id);
                    }
                }
            }
        }
    }

    /// Têtes de l'époque courante, la plus récente d'abord (numéro décroissant, puis identifiant).
    ///
    /// Les versions des époques précédentes ne sont jamais tête ; si l'époque courante n'a encore aucune
    /// version, la tête est sa base (si on la connaît).
    pub fn heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let mut heads: Vec<(&VersionId, &SignedVersion)> =
            self.versions.iter().filter(|(id, v)| v.header.epoch == state.epoch && !self.has_children(id)).collect();
        if heads.is_empty() && state.epoch > 0 {
            if let Some(base) = state.base_for_epoch(state.epoch) {
                if let Some((id, v)) = self.versions.get_key_value(&base) {
                    heads.push((id, v));
                }
            }
        }
        heads.sort_by(|a, b| b.1.header.number.cmp(&a.1.header.number).then(a.0.cmp(b.0)));
        heads.into_iter().map(|(_, v)| v).collect()
    }

    /// Plusieurs têtes : le groupe doit choisir.
    pub fn is_fork(&self, state: &GroupState) -> bool {
        self.heads(state).len() > 1
    }

    /// Têtes qui comptent encore : les têtes brutes ([`VersionGraph::heads`]) sans celles qu'une résolution de fourche a
    /// absorbées. Une tête brute est absorbée quand l'ascendance d'une autre tête contient une `Restore` de son monde
    /// (même collection) : la résolution a posé cette `Restore` sur l'autre branche, puis la partie a continué
    /// dessus. Sans cette règle, la tête gardée et les `Restore` de la résolution redeviendraient une fourche à la
    /// première partie suivante. Même ordre que [`VersionGraph::heads`].
    pub fn open_heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let raw = self.heads(state);
        if raw.len() < 2 {
            return raw;
        }
        let ids: Vec<VersionId> = raw.iter().map(|v| v.id()).collect();
        raw.into_iter()
            .enumerate()
            .filter(|(i, h)| {
                let hid = ids[*i];
                let h_is_restore = matches!(h.header.kind, VersionKind::Restore { .. });
                !ids.iter().enumerate().any(|(j, other)| {
                    if j == *i {
                        return false;
                    }
                    let anc = self.ancestry(other);
                    // Une `Restore` encore tête n'est absorbée que par un ancêtre strict d'une autre tête qui porte son
                    // monde (deux `Restore` jumelles ne s'absorbent pas l'une l'autre) ; une autre tête, par une
                    // `Restore` de son monde, y compris la tête elle-même.
                    let skip = usize::from(h_is_restore);
                    anc.iter().skip(skip).filter(|a| **a != hid).filter_map(|a| self.versions.get(a)).any(|a| {
                        (h_is_restore || matches!(a.header.kind, VersionKind::Restore { .. }))
                            && a.header.collection == h.header.collection
                    })
                })
            })
            .map(|(_, h)| h)
            .collect()
    }

    /// Têtes distinctes à présenter : [`VersionGraph::open_heads`], une seule par monde (collection), la plus avancée.
    /// Plus d'une : fourche.
    pub fn effective_heads(&self, state: &GroupState) -> Vec<&SignedVersion> {
        let mut by_world: std::collections::BTreeMap<BlobHash, &SignedVersion> = std::collections::BTreeMap::new();
        for v in self.open_heads(state) {
            match by_world.get(&v.header.collection) {
                Some(cur)
                    if (cur.header.number, std::cmp::Reverse(cur.id()))
                        >= (v.header.number, std::cmp::Reverse(v.id())) => {}
                _ => {
                    by_world.insert(v.header.collection, v);
                }
            }
        }
        let mut out: Vec<&SignedVersion> = by_world.into_values().collect();
        out.sort_by(|a, b| b.header.number.cmp(&a.header.number).then(a.id().cmp(&b.id())));
        out
    }

    /// La tête la plus avancée (numéro le plus haut ; à égalité, l'identifiant le plus petit), si elle existe.
    pub fn latest_by_number(&self, state: &GroupState) -> Option<&SignedVersion> {
        self.heads(state).into_iter().next()
    }

    /// Ancêtres connus de `id`, `id` compris, du plus récent au plus ancien. Vide si `id` est inconnu.
    pub fn ancestry(&self, id: &VersionId) -> Vec<VersionId> {
        let mut out = Vec::new();
        let mut cur = Some(*id);
        while let Some(c) = cur {
            let Some(v) = self.versions.get(&c) else { break };
            out.push(c);
            cur = v.header.parent;
            if out.len() > self.versions.len() {
                break; // garde-fou : l'insertion garantit l'absence de cycle
            }
        }
        out
    }

    /// `ancestor` est-il `id` ou l'un de ses ancêtres connus ?
    pub fn is_ancestor(&self, ancestor: &VersionId, id: &VersionId) -> bool {
        self.ancestry(id).contains(ancestor)
    }

    /// Dernier point de reprise de l'époque courante signé par `author` (le plus haut numéro).
    pub fn latest_checkpoint_by(&self, state: &GroupState, author: &PeerKey) -> Option<&SignedVersion> {
        self.versions
            .iter()
            .filter(|(_, v)| {
                v.header.kind == VersionKind::Checkpoint && v.header.author == *author && v.header.epoch == state.epoch
            })
            .max_by(|a, b| a.1.header.number.cmp(&b.1.header.number).then(b.0.cmp(a.0)))
            .map(|(_, v)| v)
    }

    /// Pointes des époques révolues qui ne sont pas la tête : branches stockées, restaurables, jamais tête.
    /// Triées par numéro décroissant puis identifiant.
    pub fn side_branches(&self, state: &GroupState) -> Vec<SideBranch> {
        let heads = self.heads(state);
        let head_ids: BTreeSet<VersionId> = heads.iter().map(|v| v.id()).collect();
        let mainline: BTreeSet<VersionId> =
            if heads.len() == 1 { self.ancestry(&heads[0].id()).into_iter().collect() } else { BTreeSet::new() };
        let mut out: Vec<SideBranch> = self
            .versions
            .iter()
            .filter(|(id, v)| v.header.epoch < state.epoch && !self.has_children(id) && !head_ids.contains(id))
            .map(|(id, v)| SideBranch {
                tip: *id,
                author: v.header.author,
                number: v.header.number,
                epoch: v.header.epoch,
                fork_point: self.ancestry(id).into_iter().find(|a| mainline.contains(a)),
            })
            .collect();
        out.sort_by(|a, b| b.number.cmp(&a.number).then(a.tip.cmp(&b.tip)));
        out
    }
}

#[cfg(test)]
mod tests;
