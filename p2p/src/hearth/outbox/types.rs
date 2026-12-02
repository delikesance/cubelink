//! Types de la file : entrée, cible de remise, erreurs et rapport de passage.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::hearth::model::GroupId;
use crate::hearth::version::{BlobHash, SignedVersion, VersionId};

/// Erreurs de la file (messages affichables).
#[derive(Debug, Error)]
pub enum OutboxError {
    #[error("erreur disque ({context}) : {message}")]
    Io { context: String, message: String },
    #[error("la file d'envoi est pleine")]
    Full,
    #[error("version invalide : {0}")]
    Invalid(String),
}

pub(super) fn io_err(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> OutboxError {
    let context = context.into();
    move |e| OutboxError::Io { context, message: e.to_string() }
}

/// Une version à pousser, et où elle en est.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxEntry {
    pub version: SignedVersion,
    /// Secondes depuis l'epoch Unix.
    pub queued_at: u64,
    /// Gardiens déjà servis (identifiants de [`Replica::id`]) : ils ne reçoivent pas deux fois la même entrée.
    #[serde(default)]
    pub delivered: BTreeSet<String>,
    /// Membres qui ont répondu `Stored` (collection entière) ; l'entrée part quand il y en a assez.
    #[serde(default)]
    pub stored: BTreeSet<String>,
    /// Membres qui ont refusé définitivement : identifiant, raison. Ils ne sont plus retentés.
    #[serde(default)]
    pub refused: BTreeMap<String, String>,
    /// Remise abandonnée (trop de refus pour atteindre le quorum) : raison. L'entrée reste en file, épinglée.
    #[serde(default)]
    pub failed: Option<String>,
    /// Tentatives de remise échouées.
    #[serde(default)]
    pub attempts: u32,
    /// Dernière erreur (texte borné).
    #[serde(default)]
    pub last_error: Option<String>,
}

impl OutboxEntry {
    pub fn id(&self) -> VersionId {
        self.version.id()
    }

    pub fn group_id(&self) -> GroupId {
        self.version.header.group_id
    }

    /// Collection de blobs de la version.
    pub fn collection(&self) -> BlobHash {
        self.version.header.collection
    }
}

/// Nature d'une cible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaKind {
    /// Un membre du groupe : sa remise libère l'entrée.
    Member,
    /// Un gardien (réseau de relais) : il garde la version chiffrée, sans libérer l'entrée.
    Guardian,
}

/// Échec d'une remise.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct PushError {
    pub message: String,
    /// Refus **définitif** de la cible (elle a répondu qu'elle ne prendrait pas cette version) : inutile de réessayer.
    pub refused: bool,
}

impl PushError {
    /// Échec ordinaire : la cible sera retentée au passage suivant.
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), refused: false }
    }

    /// Refus définitif, `reason` étant un code court (`oversize`).
    pub fn refused(reason: impl Into<String>) -> Self {
        Self { message: reason.into(), refused: true }
    }
}

/// Une cible où pousser les versions. `push` rend `Ok` seulement quand la cible a **tout** (en-tête et contenu).
pub trait Replica: Send + Sync {
    /// Identifiant stable de la cible (clé du membre, identifiant du gardien).
    fn id(&self) -> String;
    fn kind(&self) -> ReplicaKind;
    /// Cette cible concerne-t-elle ce groupe ?
    fn serves(&self, group: &GroupId) -> bool;
    fn push<'a>(&'a self, entry: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>>;
}

/// Bilan d'un passage de [`Outbox::drain`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DrainReport {
    /// Versions remises à assez de membres (retirées de la file).
    pub delivered: Vec<VersionId>,
    /// Entrées encore en file après le passage.
    pub pending: usize,
    /// Remises échouées : version, cible, raison.
    pub failures: Vec<(VersionId, String, String)>,
    /// Un autre passage était en cours : rien n'a été fait.
    pub busy: bool,
}

/// Donne le nombre d'**autres** membres d'un groupe (le quorum en découle).
pub type OthersFn = Arc<dyn Fn(&GroupId) -> usize + Send + Sync>;

/// Dit si une clé (hex) est encore un autre membre du groupe : un accusé d'un membre parti ne compte plus.
pub type MemberFn = Arc<dyn Fn(&GroupId, &str) -> bool + Send + Sync>;
