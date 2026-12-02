//! Erreurs de stockage.

use std::io;

use thiserror::Error;

use crate::hearth::model::ModelError;
use crate::hearth::version::VersionError;

/// Erreurs de stockage (messages affichables).
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("erreur disque ({context}) : {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("données du groupe corrompues : {0}")]
    Corrupt(String),
    #[error("ce groupe existe déjà")]
    AlreadyExists,
    #[error("groupe introuvable")]
    NotFound,
    #[error("la chaîne d'opérations reçue diverge de la nôtre")]
    Diverged,
    #[error("trop de propositions en peu de temps de la part de ce membre")]
    TooManyProposals,
    #[error("la proposition n'est pas signée par son auteur")]
    ProposerNotSigned,
    #[error("la version de départ choisie ne convient pas : {0}")]
    BadContinueBase(&'static str),
    #[error("proposition inconnue")]
    UnknownProposal,
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Version(#[from] VersionError),
}

pub(super) fn io_err(context: impl Into<String>) -> impl FnOnce(io::Error) -> StoreError {
    let context = context.into();
    move |source| StoreError::Io { context, source }
}
