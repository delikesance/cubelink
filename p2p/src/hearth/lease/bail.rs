//! Le bail : phase, identifiant, signature et validation.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{LEASE_DOMAIN, LEASE_FORMAT, LEASE_TTL_SECS, MAX_LEASE_TTL_SECS};
use crate::hearth::model::{hex_bytes, sign_domain, verify_domain, GroupId, GroupState, HearthSigner, Sig};
use crate::hearth::version::{VersionGraph, VersionId};
use crate::presence::PeerKey;

/// Identifiant d'une partie : 16 octets aléatoires.
pub type LeaseId = [u8; 16];

/// Nouvel identifiant de bail.
pub fn new_lease_id() -> LeaseId {
    use rand::Rng;
    let mut b = [0u8; 16];
    rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut b);
    b
}

/// Où en est le titulaire : il prépare son serveur, ou il le sert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LeasePhase {
    /// Installation et démarrage du serveur en cours : rien à rejoindre encore.
    Starting,
    /// Le serveur répond : on peut s'y connecter.
    #[default]
    Ready,
}

/// Bail d'hôte d'un groupe, signé par son titulaire (voir [`Lease::signed`] et [`Lease::verify`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub format: u32,
    pub group_id: GroupId,
    /// Époque du groupe au moment de l'annonce.
    pub epoch: u64,
    #[serde(with = "hex_bytes")]
    pub holder: PeerKey,
    /// Appareil du titulaire (la clé du nœud, égale à `holder` pour l'instant).
    #[serde(with = "hex_bytes")]
    pub device_id: PeerKey,
    /// Identifiant de la partie (un nonce par partie).
    #[serde(with = "hex_bytes")]
    pub lease_id: LeaseId,
    /// Version dont part la partie (`None` : premier hébergement du groupe).
    pub base_version: Option<VersionId>,
    /// Numéro de `base_version` (0 sans base).
    pub base_number: u64,
    /// Compteur croissant de l'hôte pour cette partie (1, 2, …).
    pub seq: u64,
    pub ttl_secs: u32,
    /// Phase de la partie.
    #[serde(default)]
    pub phase: LeasePhase,
    /// Signature du titulaire sur [`Lease::canonical`] (domaine [`LEASE_DOMAIN`]).
    pub sig: Sig,
}

/// Le bail tel qu'il circule : signé.
pub type SignedLease = Lease;

impl Lease {
    /// Premier bail d'une partie (`seq = 1`, durée de vie standard, nouveau `lease_id`, époque 0), **non signé** :
    /// voir [`Lease::at_epoch`] et [`Lease::signed`].
    pub fn new(group_id: GroupId, holder: PeerKey, base: Option<(VersionId, u64)>) -> Self {
        Self {
            format: LEASE_FORMAT,
            group_id,
            epoch: 0,
            holder,
            device_id: holder,
            lease_id: new_lease_id(),
            base_version: base.map(|b| b.0),
            base_number: base.map_or(0, |b| b.1),
            seq: 1,
            ttl_secs: LEASE_TTL_SECS,
            phase: LeasePhase::Ready,
            sig: Sig([0; 64]),
        }
    }

    /// Premier bail d'une partie dont le serveur n'est pas encore prêt.
    pub fn starting(group_id: GroupId, holder: PeerKey, base: Option<(VersionId, u64)>) -> Self {
        Self { phase: LeasePhase::Starting, ..Self::new(group_id, holder, base) }
    }

    /// Le même bail pour une autre époque.
    pub fn at_epoch(self, epoch: u64) -> Self {
        Self { epoch, ..self }
    }

    /// Le même bail pour une autre partie (`lease_id` imposé).
    pub fn with_lease_id(self, lease_id: LeaseId) -> Self {
        Self { lease_id, ..self }
    }

    /// Le même bail une fois le serveur prêt (`seq` continue). À signer de nouveau.
    pub fn ready(&self) -> Self {
        Self { phase: LeasePhase::Ready, seq: self.seq.saturating_add(1), ..self.clone() }
    }

    /// Bail suivant (même partie, `seq + 1`) à envoyer au prochain renouvellement. À signer de nouveau.
    pub fn renewed(&self) -> Self {
        Self { seq: self.seq.saturating_add(1), ..self.clone() }
    }

    /// Octets signés : tous les champs, dans un ordre et une largeur fixes (la signature ne dépend pas du JSON).
    pub fn canonical(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(256);
        b.extend_from_slice(&self.format.to_be_bytes());
        b.extend_from_slice(&self.group_id.0);
        b.extend_from_slice(&self.epoch.to_be_bytes());
        b.extend_from_slice(&self.holder);
        b.extend_from_slice(&self.device_id);
        b.extend_from_slice(&self.lease_id);
        match &self.base_version {
            Some(v) => {
                b.push(1);
                b.extend_from_slice(&v.0);
            }
            None => b.push(0),
        }
        b.extend_from_slice(&self.base_number.to_be_bytes());
        b.extend_from_slice(&self.seq.to_be_bytes());
        b.extend_from_slice(&self.ttl_secs.to_be_bytes());
        b.push(match self.phase {
            LeasePhase::Starting => 0,
            LeasePhase::Ready => 1,
        });
        b
    }

    /// Signe le bail (le signataire doit être le titulaire).
    pub fn signed(mut self, signer: &dyn HearthSigner) -> Self {
        self.sig = sign_domain(signer, LEASE_DOMAIN, &self.canonical());
        self
    }

    /// La signature est celle du titulaire sur ce contenu.
    pub fn verify(&self) -> bool {
        verify_domain(&self.holder, LEASE_DOMAIN, &self.canonical(), &self.sig)
    }

    /// Contrôle complet d'un bail reçu de `from` (identité de la connexion) : contenu (`validate`), émetteur =
    /// titulaire = appareil, signature.
    pub fn check_received(&self, state: &GroupState, from: &PeerKey) -> Result<(), LeaseError> {
        self.validate(state)?;
        if self.holder != *from || self.device_id != *from {
            return Err(LeaseError::SenderMismatch);
        }
        if !self.verify() {
            return Err(LeaseError::BadSignature);
        }
        Ok(())
    }

    /// Contrôle d'un bail reçu (le contenu vient d'un pair), sans le graphe des versions.
    pub fn validate(&self, state: &GroupState) -> Result<(), LeaseError> {
        if self.group_id != state.id {
            return Err(LeaseError::WrongGroup);
        }
        if self.format != LEASE_FORMAT {
            return Err(LeaseError::BadFormat);
        }
        if !state.is_member(&self.holder) {
            return Err(LeaseError::NotMember);
        }
        if self.epoch != state.epoch {
            return Err(LeaseError::WrongEpoch);
        }
        if self.ttl_secs == 0 || self.ttl_secs > MAX_LEASE_TTL_SECS {
            return Err(LeaseError::BadTtl);
        }
        if self.base_version.is_none() != (self.base_number == 0) {
            return Err(LeaseError::BadBase);
        }
        Ok(())
    }

    /// Confronte la base déclarée à notre graphe : un numéro qui contredit l'en-tête local de la base est rejeté. Une
    /// base que nous ne connaissons pas encore n'est pas rejetée (elle sera synchronisée) mais ne donne aucun avantage
    /// au départage.
    pub fn check_base(&self, graph: &VersionGraph) -> Result<(), LeaseError> {
        if let Some(v) = self.base_version.as_ref().and_then(|b| graph.get(b)) {
            if v.header.group_id != self.group_id || v.header.number != self.base_number {
                return Err(LeaseError::BadBase);
            }
        }
        Ok(())
    }

    pub(super) fn ttl(&self) -> Duration {
        Duration::from_secs(u64::from(self.ttl_secs))
    }
}

/// Erreurs sur un bail reçu (messages affichables).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LeaseError {
    #[error("bail d'un autre groupe")]
    WrongGroup,
    #[error("le titulaire du bail n'est pas membre du groupe")]
    NotMember,
    #[error("durée de vie du bail invalide")]
    BadTtl,
    #[error("version de base et numéro de base incohérents")]
    BadBase,
    #[error("le bail n'est pas annoncé par son titulaire")]
    SenderMismatch,
    #[error("signature du bail invalide")]
    BadSignature,
    #[error("format de bail inconnu")]
    BadFormat,
    #[error("le bail n'est pas de l'époque courante du groupe")]
    WrongEpoch,
    #[error("trop de groupes suivis")]
    TooManyGroups,
}
