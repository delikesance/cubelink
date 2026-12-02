//! Hearth : modèle d'un groupe, chaîne d'opérations signées et gouvernance (voir `docs/hearth.md`, § 3.1).
//!
//! Logique pure, sans réseau ni disque : tout ce qui vient d'un pair est validé ici (tailles, signatures, règles).
//!
//! # Chaîne d'opérations
//!
//! L'état d'un groupe ([`GroupState`]) se reconstruit avec [`replay`] à partir d'une liste de [`SignedOp`]
//! numérotées `op_seq = 1, 2, …`. Chaque opération porte l'empreinte (BLAKE3) de la précédente (`prev`, 32 octets
//! à zéro pour la première) : la chaîne ne peut ni être réordonnée, ni tronquée au milieu, ni recoupée.
//!
//! # Encodage canonique et signature
//!
//! Le « corps » signé d'une opération est `{ op_seq, prev, op }`. Son encodage canonique est le JSON compact
//! (UTF-8, sans espace) produit par `serde_json` à partir des types ci-dessous : les structures ont un **ordre de
//! champs fixe** (celui de leur déclaration), les ensembles de clés sont des `BTreeSet` (ordre croissant), les
//! clés et signatures sont du hexadécimal minuscule, les énumérations portent leur étiquette en premier champ
//! (`"type"`). L'encodage est toujours recalculé à partir de la valeur typée, jamais copié depuis les octets reçus.
//!
//! * empreinte de l'opération = `BLAKE3(encodage canonique du corps)` (les signatures n'y entrent pas, sinon deux
//!   ensembles de signatures valides donneraient deux chaînes) ;
//! * message signé = [`OP_DOMAIN`] `||` encodage canonique du corps (séparation de domaine) ;
//! * signature = ed25519 stricte de la clé d'identité Cubelink.
//!
//! # Gouvernance
//!
//! | Opération | Autorisation |
//! |---|---|
//! | `Create` | un seul signataire : le créateur |
//! | `AddMember`, `RemoveMember`, `PackUpdate` | `Creator` : la signature du créateur ; `Majority` : majorité stricte des membres |
//! | `ContinueWithout` | majorité stricte des membres **hors absent** (l'absent ne peut pas signer) ; l'opération atteste
//! que l'absent n'a pas donné signe de vie depuis au moins 7 jours (`absent_since`, `at`) |
//! | `SetGovernance` | le créateur seul, ou la majorité stricte des autres membres une fois le créateur absent depuis
//! 30 jours de plus que le délai du `ContinueWithout` qui l'a écarté |
//! | `Leave` | le membre qui part, seul |
//!
//! Écarts et précisions par rapport à la spec :
//! * `Create` porte aussi l'identifiant du groupe (`id`) ; `members` liste les membres autres que le créateur
//!   (le créateur est toujours membre, il est ajouté d'office) ;
//! * un `Leave` du créateur sous gouvernance `Creator` bascule en `Majority` (sinon plus personne ne gouverne) ;
//! * `ContinueWithout` ne change **pas** la gouvernance, même quand l'absent est le créateur : les membres qui restent
//!   jouent sur la nouvelle époque mais n'invitent ni ne retirent personne tant que `SetGovernance` n'a pas basculé
//!   en `Majority`, ce qu'il ne peut faire que 30 jours après la décision ;
//! * le créateur ne peut pas être retiré par `RemoveMember` tant que la gouvernance est `Creator` ;
//! * le dernier membre ne peut ni partir ni être retiré ;
//! * le fait que la clé ajoutée soit un ami du signataire n'est pas vérifiable ici : c'est au protocole.

mod crypto;
mod encoding;
mod error;
mod ids;
mod op;
mod proposal;
mod rules;
mod state;
#[cfg(test)]
mod tests;

pub(crate) use crypto::{is_hash_hex, sign_domain, text_ok, verify_domain};
pub use crypto::{HearthSigner, Sig};
pub(crate) use encoding::{decode_array, hex_bytes, hex_key_set, sig_list};
pub use error::ModelError;
pub use ids::{GroupId, PackPin};
use op::check_create;
pub use op::{canonical_body, op_hash, GroupOp, SignedOp};
pub use proposal::Proposal;
pub use rules::replay;
use rules::verify_signatures;
pub use state::{Continuation, Governance, GroupState};

/// Séparation de domaine des signatures d'opérations.
pub const OP_DOMAIN: &[u8] = b"cubelink/hearth/op/1";
/// Nombre maximal de membres d'un groupe.
pub const MAX_MEMBERS: usize = 64;
/// Longueur maximale (en caractères) du nom d'un groupe.
pub const MAX_NAME_CHARS: usize = 64;
/// Nombre maximal d'opérations dans une chaîne (borne la mémoire et le temps de rejeu).
pub const MAX_OPS: usize = 10_000;
/// Absence minimale avant de continuer sans un membre : 7 jours sans signe de vie.
pub const MIN_ABSENCE_SECS: u64 = 7 * 24 * 3600;
/// Délai, après un `ContinueWithout` visant le créateur, avant que les autres membres puissent passer en `Majority`.
pub const DORMANCY_SECS: u64 = 30 * 24 * 3600;
/// Empreinte d'une opération (BLAKE3).
pub type OpHash = [u8; 32];
/// Valeur de `prev` de la première opération.
pub const GENESIS_PREV: OpHash = [0; 32];

const MAX_MC_CHARS: usize = 32;
const MAX_LOADER_VERSION_CHARS: usize = 64;

// ---------------------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------------------
// État du groupe
// ---------------------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------------------
// Propositions et votes
// ---------------------------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------------------------
// Aides de test partagées avec `version` et `lease`
// ---------------------------------------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod testutil {
    use std::collections::BTreeSet;

    use core_lib::types::{Loader, LoaderSpec};
    use ed25519_dalek::SigningKey;

    use super::{GroupId, GroupState, HearthSigner, PackPin, SignedOp};
    use crate::presence::PeerKey;

    pub fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    pub fn pack() -> PackPin {
        PackPin {
            manifest_hash: "ab".repeat(32),
            minecraft: "1.21.1".into(),
            loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
        }
    }

    /// Groupe créé par la clé `seeds[0]`, avec les autres graines comme membres.
    pub fn group(seeds: &[u8]) -> GroupState {
        let creator = key(seeds[0]);
        let others: BTreeSet<PeerKey> = seeds[1..].iter().map(|s| key(*s).peer_key()).collect();
        let op = SignedOp::create(&creator, GroupId([7; 16]), "Les copains", pack(), &others).unwrap();
        GroupState::from_create(&op).unwrap()
    }
}
