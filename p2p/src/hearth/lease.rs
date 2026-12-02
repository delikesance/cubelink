//! Hearth : bail d'hôte et décision du bouton Jouer (voir `docs/hearth.md`, § 3.3).
//!
//! Logique pure. Un seul serveur à la fois par groupe : l'hôte annonce un [`Lease`] toutes les
//! [`LEASE_RENEW_INTERVAL`] aux membres en ligne ; chaque récepteur le garde [`LEASE_TTL_SECS`] **à partir de sa
//! réception** (aucune horloge partagée). Le temps est un `std::time::Instant` passé en paramètre : les tests le
//! font avancer sans dormir.
//!
//! Précisions par rapport à la spec :
//! * le bail est **signé** ([`SignedLease`] = [`Lease`], domaine [`LEASE_DOMAIN`]) : `epoch`, `device_id` (la clé du
//!   nœud, pour l'instant), `lease_id` (16 octets aléatoires par partie), `seq`, base et phase. Un bail reçu est
//!   accepté si l'émetteur de la connexion est le titulaire **et** son appareil, si le titulaire est membre, si
//!   l'époque est l'époque courante, si la signature est bonne et si la base n'est pas contredite par l'en-tête local ;
//! * `base_version` est une `Option` (le premier hébergement d'un groupe n'a aucune version) et le bail porte le
//!   numéro de cette base (`base_number`, 0 sans base), à titre d'affichage seulement : un bail dont la base est
//!   connue de nous et dont le numéro la contredit est rejeté, et le départage ne s'en sert jamais (voir
//!   [`rank_leases`] : phase, puis ascendance dans le graphe local, puis plus petite clé) ;
//! * un bail annoncé en phase [`LeasePhase::Starting`] dit « je prépare le serveur » (installation, démarrage d'un gros
//!   pack : 2 à 6 minutes) ; il est renouvelé comme les autres et devient `Ready` quand le serveur répond ;
//! * `LeaseRelease` porte `lease_id` et `last_seq` : le récepteur garde une **pierre tombale** `lease_id -> last_seq`
//!   [`TOMBSTONE_TTL`] et ignore tout bail de ce `lease_id` ; un bail remplacé par un autre `lease_id` du même titulaire
//!   est tombalisé de même (`Observed::Superseded`). Hors pierre tombale, un `seq` inférieur ou égal au dernier vu
//!   (même `lease_id`) est ignoré ;
//! * prise du bail en deux phases : [`Claim`] envoyé aux membres joignables, chaque témoin répond [`ClaimReply`]
//!   (verrou sur le **premier** claim, voir [`LeaseTable::claim`]), puis [`claim_outcome`] : majorité stricte des
//!   membres (le candidat compte pour lui) = bail **sûr**, sinon **au mieux** ;
//! * [`ProbeRound`] : la ronde `Hello` complète (réponses et injoignables) que reçoit [`decide`] ;
//! * auto-exclusion après veille : [`HostFence`] compare l'écart d'horloge murale et l'écart monotone (horloge
//!   injectable, [`Clock`]) ;
//! * un titulaire dont le tunnel échoue deux fois en trois minutes est ignoré quinze minutes (preuve de service,
//!   [`LeaseTable::report_unreachable`]) : un bail annoncé sans serveur derrière ne bloque pas le groupe.
//!
//! Un bail qui expire sans `LeaseRelease` est une partie **mal terminée** ([`LeaseTable::unclean`]) : elle reste
//! visible jusqu'à ce qu'elle soit résolue (un autre bail est accepté, `LeaseRelease` tardif, `revoke`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::hearth::model::GroupId;
use crate::presence::PeerKey;

mod arbitrate;
mod bail;
mod claim;
mod decide;
mod fence;
mod table;

pub use arbitrate::{arbitrate, arbitrate_marked, compare_bases, duel, rank_leases, Arbitration, BaseOrder};
pub use bail::{new_lease_id, Lease, LeaseError, LeaseId, LeasePhase, SignedLease};
pub use claim::{claim_outcome, majority, Claim, ClaimConflict, ClaimOutcome, ClaimReply, ConflictKind, ReleaseReason};
pub use decide::{decide, decide_from, DecideInput, Decision, OnlineMember, ProbeRound, UncleanLease};
pub use fence::{fence_action, Clock, FenceAction, FenceReason, FenceVerdict, HostFence, ManualClock, SystemClock};
pub use table::Observed;

/// Durée de vie d'un bail chez le récepteur.
pub const LEASE_TTL_SECS: u32 = 90;
/// Durée de vie maximale acceptée d'un bail reçu.
pub const MAX_LEASE_TTL_SECS: u32 = 90;
/// Intervalle de renouvellement par l'hôte.
pub const LEASE_RENEW_INTERVAL: Duration = Duration::from_secs(30);
/// Attente d'une contre-annonce après avoir annoncé son propre bail.
pub const CONFLICT_WAIT: Duration = Duration::from_secs(2);
/// Nombre maximal de groupes suivis par la table.
pub const MAX_GROUPS: usize = 256;
/// Échecs de connexion au tunnel d'un titulaire, dans [`UNREACHABLE_WINDOW`], avant d'ignorer son bail.
pub const UNREACHABLE_FAILS: usize = 2;
/// Fenêtre de comptage des échecs de connexion.
pub const UNREACHABLE_WINDOW: Duration = Duration::from_secs(3 * 60);
/// Durée pendant laquelle le bail d'un titulaire injoignable est ignoré.
pub const UNREACHABLE_IGNORE: Duration = Duration::from_secs(15 * 60);
/// Nombre maximal de titulaires suivis pour la preuve de service (borne mémoire).
const MAX_UNREACHABLE: usize = 1024;
/// Domaine de signature d'un bail.
pub const LEASE_DOMAIN: &[u8] = b"cubelink/hearth/lease/1";
/// Format du bail signé.
pub const LEASE_FORMAT: u32 = 1;
/// Délai pour joindre un membre lors de la prise du bail (connexion, relais compris).
pub const CLAIM_TIMEOUT: Duration = Duration::from_secs(5);
/// Durée du verrou d'un témoin sur le premier claim, à défaut de premier renouvellement `Starting`.
pub const CLAIM_LOCK_TTL: Duration = Duration::from_secs(90);
/// Durée d'une pierre tombale `lease_id -> last_seq`.
pub const TOMBSTONE_TTL: Duration = Duration::from_secs(10 * 60);
/// Nombre maximal de pierres tombales gardées (borne mémoire).
const MAX_TOMBSTONES: usize = 4096;
/// Pierres tombales gardées par titulaire.
const MAX_TOMBSTONES_PER_HOLDER: usize = 64;
/// Écart entre horloge murale et horloge monotone au-delà duquel un hôte ne renouvelle pas (veille, horloge changée).
pub const FENCE_SKEW: Duration = Duration::from_secs(60);

/// Ce qu'un témoin sait d'un `lease_id` fini.
#[derive(Debug, Clone, Copy)]
struct Tomb {
    last_seq: u64,
    at: Instant,
    superseded: bool,
}

/// Premier claim vu par ce témoin : verrou jusqu'au premier bail de ce `lease_id` (à défaut, [`CLAIM_LOCK_TTL`]).
#[derive(Debug, Clone)]
struct ClaimLock {
    claim: Claim,
    at: Instant,
}

#[derive(Debug, Clone)]
struct Entry {
    lease: Lease,
    received: Instant,
}

/// Baux connus, par groupe puis par titulaire. En mémoire seulement : après un redémarrage, les annonces des
/// membres en ligne la reconstruisent en moins de 30 s.
#[derive(Debug, Default)]
pub struct LeaseTable {
    groups: HashMap<GroupId, HashMap<PeerKey, Entry>>,
    /// Preuve de service : échecs de connexion au tunnel d'un titulaire, par groupe et titulaire.
    unreachable: HashMap<(GroupId, PeerKey), Unreachable>,
    /// Pierres tombales : `lease_id` fini, avec son dernier `seq`.
    tombstones: HashMap<(PeerKey, LeaseId), Tomb>,
    /// Verrou du premier claim, par groupe.
    locks: HashMap<GroupId, ClaimLock>,
}

#[derive(Debug, Default)]
struct Unreachable {
    fails: Vec<Instant>,
    ignored_until: Option<Instant>,
}

#[cfg(test)]
mod tests;
