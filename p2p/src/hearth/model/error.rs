//! Erreurs du modèle.

use thiserror::Error;

/// Erreurs de validation du modèle (messages affichables).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("nom de groupe invalide (1 à 64 caractères, sans caractère de contrôle)")]
    InvalidName,
    #[error("modpack épinglé invalide : {0}")]
    InvalidPack(&'static str),
    #[error("trop de membres (64 au maximum)")]
    TooManyMembers,
    #[error("chaîne d'opérations vide")]
    EmptyChain,
    #[error("chaîne d'opérations trop longue")]
    TooManyOps,
    #[error("la première opération doit créer le groupe")]
    FirstMustBeCreate,
    #[error("la création du groupe ne peut pas être répétée")]
    CreateNotFirst,
    #[error("la création doit être signée par le seul créateur")]
    BadCreateSigners,
    #[error("numéro d'opération {got} au lieu de {expected}")]
    BadSeq { expected: u64, got: u64 },
    #[error("l'opération ne suit pas la précédente (empreinte différente)")]
    BrokenChain,
    #[error("aucune signature")]
    NoSignature,
    #[error("trop de signatures")]
    TooManySignatures,
    #[error("signataire en double")]
    DuplicateSigner,
    #[error("signature invalide")]
    BadSignature,
    #[error("signataire ou cible qui n'est pas membre du groupe")]
    NotMember,
    #[error("déjà membre du groupe")]
    AlreadyMember,
    #[error("signatures insuffisantes ({have} sur {need})")]
    NotAuthorized { have: usize, need: usize },
    #[error("le membre absent ne peut pas voter sa propre mise à l'écart")]
    AbsentCannotVote,
    #[error("le créateur ne peut pas être retiré tant qu'il gouverne seul")]
    CannotRemoveCreator,
    #[error("le dernier membre ne peut pas quitter le groupe")]
    LastMember,
    #[error("le modpack épinglé est déjà celui-ci")]
    PackUnchanged,
    #[error("il faut au moins deux membres pour continuer sans l'un d'eux")]
    NeedsTwoMembers,
    #[error("proposition périmée : la chaîne a avancé")]
    StaleProposal,
    #[error("on ne continue sans un membre qu'après 7 jours sans signe de vie de sa part")]
    AbsenceTooShort,
    #[error("le groupe est déjà gouverné à la majorité")]
    AlreadyMajority,
    #[error("le créateur n'est pas absent depuis assez longtemps pour que les autres membres décident à sa place")]
    CreatorNotDormant,
}
