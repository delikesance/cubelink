//! Hearth : stockage disque d'un groupe (voir `docs/hearth.md`, § 5).
//!
//! ```text
//! <racine>/<group_id hex>/
//!   ops.jsonl            chaîne d'opérations signées (une par ligne)
//!   versions/<id>.json   en-têtes de version signés
//!   proposals/<id>.json  propositions en attente de votes
//!   group.key            clé de groupe (32 octets aléatoires, jamais dans une opération)
//!   world/ outbox/ server/   (réservés : monde matérialisé, file d'envoi, serveur dédié)
//! ```
//!
//! * Toute écriture est **atomique** : fichier temporaire dans le même dossier, `fsync`, puis `rename`. Un arrêt
//!   brutal laisse l'ancien contenu ou le nouveau, jamais un fichier tronqué.
//! * Rien n'est cru sur parole à la relecture : la chaîne passe par [`replay`] (numéros, chaînage, signatures,
//!   gouvernance) et chaque version par [`VersionGraph::insert`]. Une chaîne invalide est une erreur
//!   ([`StoreError::Corrupt`]) ; une version ou une proposition invalide est écartée et listée
//!   ([`Group::skipped`]) sans bloquer le groupe.
//! * Les tailles lues sur le disque sont bornées, comme celles qui viennent du réseau.
//! * Tout est synchrone et rapide (quelques petits fichiers) ; un appelant asynchrone peut passer par
//!   `spawn_blocking` pour un monde de plusieurs milliers de versions.
//!
//! # Anciens membres
//!
//! Une version est valable si son auteur est membre **au moment où on l'insère** ([`VersionGraph::insert`]).
//! Quand un membre part, ses anciennes versions restent pourtant les ancêtres de la tête : sans précaution, un
//! nouvel arrivant ne pourrait plus ingérer la chaîne. [`Group::add_versions`] accepte donc la version d'un ancien
//! membre si, et seulement si, elle est l'ancêtre d'une version signée par un membre actuel (celui-ci a repris sa
//! lignée dans son propre en-tête signé). Une version d'un ancien membre qui n'a aucun descendant de ce genre reste
//! refusée : un membre retiré ne peut pas continuer à alimenter le groupe.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::hearth::model::{GroupState, OpHash, Proposal, SignedOp};
use crate::hearth::version::VersionGraph;
use crate::presence::PeerKey;

mod error;
mod files;
mod group;
mod key;
mod proposals;
mod registry;
#[cfg(test)]
mod tests;
mod versions;

use error::io_err;
pub use error::StoreError;
use files::{ever_members, json_files, json_line, parse_ops, read_bounded, read_json, sync_parent, write_atomic};
pub use key::GroupKey;
pub use proposals::ProposalStatus;
pub use registry::MAX_GROUP_MEMBERS;
use versions::insert_batch;
pub use versions::VersionsReport;

/// Taille maximale d'un fichier relu (en-tête, proposition) : au-delà, le fichier n'est pas de nous.
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Taille maximale de `ops.jsonl` (`MAX_OPS` opérations d'au plus 64 Kio chacune seraient absurdes ; 256 Mio de garde-fou).
const MAX_OPS_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Propositions en attente conservées par groupe (les plus anciennes sont évincées, en commençant par celles de l'auteur
/// qui en a le plus).
pub const MAX_PROPOSALS: usize = 10;
/// Durée de vie d'une proposition sans issue : 14 jours, comptés sur l'heure locale de réception.
pub const PROPOSAL_TTL_SECS: u64 = 14 * 24 * 3600;
/// `Propose` acceptés d'une même clé par heure.
pub const MAX_PROPOSE_PER_HOUR: usize = 5;

/// Un groupe ouvert : état, chaîne, graphe des versions, clé et propositions, avec leur copie sur le disque.
/// Chaque méthode qui modifie le groupe est tout ou rien (mémoire et disque restent cohérents) ; l'appelant
/// protège le `Group` par un verrou (`Mutex`) s'il est partagé.
#[derive(Debug)]
pub struct Group {
    dir: PathBuf,
    state: GroupState,
    ops: Vec<SignedOp>,
    ever: BTreeSet<PeerKey>,
    graph: VersionGraph,
    key: GroupKey,
    proposals: BTreeMap<OpHash, Proposal>,
    /// Heure locale (secondes Unix) de réception de chaque proposition : âge, éviction. Pas persistée : au rechargement,
    /// la date du fichier fait foi.
    proposal_times: BTreeMap<OpHash, u64>,
    /// Heures locales des `Propose` reçus, par clé émettrice : au plus [`MAX_PROPOSE_PER_HOUR`] par heure.
    propose_log: BTreeMap<PeerKey, Vec<u64>>,
    skipped: Vec<String>,
}

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Racine `hearth/` : un dossier par groupe.
#[derive(Debug, Clone)]
pub struct GroupStore {
    root: PathBuf,
}
