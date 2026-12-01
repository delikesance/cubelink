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

mod graph;
mod header;
mod heads;
#[cfg(test)]
mod tests;

pub use header::{SignedVersion, VersionError, VersionHeader, VersionId, VersionKind, VersionPoint};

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
