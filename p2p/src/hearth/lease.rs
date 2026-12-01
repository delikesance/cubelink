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
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::model::{hex_bytes, sign_domain, verify_domain, GroupId, GroupState, HearthSigner, Sig};
use super::version::{VersionGraph, VersionId, VersionPoint};
use crate::presence::PeerKey;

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

    fn ttl(&self) -> Duration {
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

/// Effet d'un bail reçu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    /// Nouveau bail, ou renouvellement plus récent : retenu.
    Accepted,
    /// Répété ou ancien (`seq` pas plus grand pour le même `lease_id`), ou `lease_id` relâché : ignoré.
    Ignored,
    /// Le `lease_id` a été remplacé par une autre partie du même titulaire : ignoré.
    Superseded,
}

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

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.received) >= self.lease.ttl()
    }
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

impl LeaseTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enregistre un bail annoncé par `from` (identité de la connexion). Un bail qui expire chez nous `ttl_secs`
    /// après **cette** réception ; un autre titulaire dont le bail avait expiré (partie mal terminée) est considéré
    /// comme résolu : quelqu'un a pris le relais. Un `lease_id` relâché ou remplacé est ignoré ; pour un même
    /// `lease_id`, un `seq` inférieur ou égal au dernier vu est ignoré ; un nouveau `lease_id` du même titulaire
    /// remplace l'ancien, qui devient une pierre tombale.
    pub fn observe(
        &mut self,
        state: &GroupState,
        graph: &VersionGraph,
        from: &PeerKey,
        lease: Lease,
        now: Instant,
    ) -> Result<Observed, LeaseError> {
        lease.check_received(state, from)?;
        lease.check_base(graph)?;
        if !self.groups.contains_key(&lease.group_id) && self.groups.len() >= MAX_GROUPS {
            return Err(LeaseError::TooManyGroups);
        }
        self.prune_tombstones(now);
        if let Some(t) = self.tombstones.get(&(lease.holder, lease.lease_id)) {
            return Ok(if t.superseded { Observed::Superseded } else { Observed::Ignored });
        }
        let mut replaced = None;
        if let Some(known) = self.groups.get(&lease.group_id).and_then(|e| e.get(&lease.holder)) {
            if known.lease.lease_id == lease.lease_id {
                if lease.seq <= known.lease.seq {
                    return Ok(Observed::Ignored);
                }
            } else {
                replaced = Some((known.lease.lease_id, known.lease.seq));
            }
        }
        let holder = lease.holder;
        if self.locks.get(&lease.group_id).is_some_and(|l| l.claim.lease_id == lease.lease_id) {
            // Le premier bail de cette partie : il protège désormais lui-même, le verrou n'a plus lieu d'être.
            self.locks.remove(&lease.group_id);
        }
        let entries = self.groups.entry(lease.group_id).or_default();
        entries.insert(holder, Entry { lease, received: now });
        entries.retain(|h, e| *h == holder || !e.expired(now));
        if let Some((id, last_seq)) = replaced {
            self.tombstone(holder, id, last_seq, true, now);
        }
        Ok(Observed::Accepted)
    }

    fn prune_tombstones(&mut self, now: Instant) {
        self.tombstones.retain(|_, t| now.saturating_duration_since(t.at) < TOMBSTONE_TTL);
    }

    /// Pierre tombale liée au titulaire : un membre ne peut enterrer que ses propres `lease_id`. Quota par titulaire
    /// (le plus ancien part) puis plafond global.
    fn tombstone(&mut self, holder: PeerKey, id: LeaseId, last_seq: u64, superseded: bool, now: Instant) {
        self.prune_tombstones(now);
        let mine: Vec<_> =
            self.tombstones.iter().filter(|((h, k), _)| *h == holder && *k != id).map(|(k, t)| (*k, t.at)).collect();
        if mine.len() >= MAX_TOMBSTONES_PER_HOLDER {
            if let Some((oldest, _)) = mine.iter().min_by_key(|(_, at)| *at) {
                self.tombstones.remove(oldest);
            }
        }
        if self.tombstones.len() >= MAX_TOMBSTONES {
            if let Some(oldest) = self.tombstones.iter().min_by_key(|(_, t)| t.at).map(|(k, _)| *k) {
                self.tombstones.remove(&oldest);
            }
        }
        self.tombstones.insert((holder, id), Tomb { last_seq, at: now, superseded });
    }

    /// Dernier `seq` d'un `lease_id` fini de ce titulaire, s'il a une pierre tombale vivante.
    pub fn tombstone_of(&self, holder: &PeerKey, id: &LeaseId, now: Instant) -> Option<u64> {
        self.tombstones
            .get(&(*holder, *id))
            .filter(|t| now.saturating_duration_since(t.at) < TOMBSTONE_TTL)
            .map(|t| t.last_seq)
    }

    /// `LeaseRelease { lease_id, last_seq }` reçu du titulaire : la partie s'est terminée proprement. Le `lease_id`
    /// devient une pierre tombale (un `Lease` tardif ne le ressuscite pas) ; le bail connu du titulaire n'est retiré que
    /// s'il porte ce `lease_id` (un relâchement périmé ne touche pas une partie plus récente) ; un verrou de claim du
    /// même `lease_id` tombe aussi. Rend vrai si un bail a été retiré.
    pub fn release_lease(
        &mut self,
        group: &GroupId,
        holder: &PeerKey,
        lease_id: &LeaseId,
        last_seq: u64,
        now: Instant,
    ) -> bool {
        self.tombstone(*holder, *lease_id, last_seq, false, now);
        if self.locks.get(group).is_some_and(|l| l.claim.lease_id == *lease_id && l.claim.holder == *holder) {
            self.locks.remove(group);
        }
        let same = self.groups.get(group).and_then(|e| e.get(holder)).is_some_and(|e| e.lease.lease_id == *lease_id);
        same && self.remove(group, holder)
    }

    /// Retire le bail d'un titulaire sans pierre tombale (il répond à une sonde sans rien héberger : un
    /// `LeaseRelease` s'est perdu).
    pub fn release(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        self.remove(group, holder)
    }

    /// Annule le bail d'un membre (`ContinueWithout`, ou partie mal terminée que le groupe a tranchée).
    pub fn revoke(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        self.remove(group, holder)
    }

    fn remove(&mut self, group: &GroupId, holder: &PeerKey) -> bool {
        let Some(entries) = self.groups.get_mut(group) else { return false };
        let removed = entries.remove(holder).is_some();
        if entries.is_empty() {
            self.groups.remove(group);
        }
        removed
    }

    /// Oublie tout ce qu'on sait d'un groupe (groupe quitté).
    pub fn forget_group(&mut self, group: &GroupId) {
        self.groups.remove(group);
        self.locks.remove(group);
        self.unreachable.retain(|(g, _), _| g != group);
    }

    /// Ce titulaire est-il ignoré (son tunnel a échoué deux fois de suite) ?
    fn ignored(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> bool {
        self.unreachable.get(&(*group, *holder)).and_then(|u| u.ignored_until).is_some_and(|t| now < t)
    }

    /// Preuve de service : la connexion au tunnel de `holder` a échoué. Au deuxième échec en trois minutes, son bail est
    /// ignoré quinze minutes. Rend vrai quand le titulaire est maintenant ignoré.
    pub fn report_unreachable(&mut self, group: &GroupId, holder: &PeerKey, now: Instant) -> bool {
        if !self.unreachable.contains_key(&(*group, *holder)) && self.unreachable.len() >= MAX_UNREACHABLE {
            self.unreachable.retain(|_, u| u.ignored_until.is_some_and(|t| now < t));
            if self.unreachable.len() >= MAX_UNREACHABLE {
                return false;
            }
        }
        let u = self.unreachable.entry((*group, *holder)).or_default();
        u.fails.retain(|t| now.saturating_duration_since(*t) < UNREACHABLE_WINDOW);
        u.fails.push(now);
        if u.fails.len() >= UNREACHABLE_FAILS {
            u.fails.clear();
            u.ignored_until = Some(now + UNREACHABLE_IGNORE);
        }
        u.ignored_until.is_some_and(|t| now < t)
    }

    /// La connexion au tunnel de `holder` a réussi : son compte d'échecs repart de zéro.
    pub fn report_reachable(&mut self, group: &GroupId, holder: &PeerKey) {
        self.unreachable.remove(&(*group, *holder));
    }

    /// Baux valides (hors titulaires ignorés), triés par clé de titulaire. Pour le gagnant du départage, voir
    /// [`LeaseTable::ranked`].
    pub fn active(&self, group: &GroupId, now: Instant) -> Vec<Lease> {
        let mut v: Vec<Lease> = self
            .groups
            .get(group)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|e| !e.expired(now) && !self.ignored(group, &e.lease.holder, now))
            .map(|e| e.lease.clone())
            .collect();
        v.sort_by_key(|l| l.holder);
        v
    }

    /// Baux valides, le gagnant du départage en premier (voir [`rank_leases`]).
    pub fn ranked(&self, group: &GroupId, graph: &VersionGraph, now: Instant) -> Vec<Lease> {
        rank_leases(self.active(group, now), graph)
    }

    /// Un bail valide du groupe (le plus petit titulaire). Sans graphe : pour les cas où un seul bail compte.
    pub fn holder(&self, group: &GroupId, now: Instant) -> Option<Lease> {
        self.active(group, now).into_iter().next()
    }

    /// Le bail valide de ce titulaire, s'il y en a un.
    pub fn lease_of(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> Option<Lease> {
        let e = self.groups.get(group)?.get(holder)?;
        (!e.expired(now) && !self.ignored(group, holder, now)).then(|| e.lease.clone())
    }

    /// Baux expirés sans `LeaseRelease` : parties mal terminées, triées par titulaire.
    pub fn unclean(&self, group: &GroupId, now: Instant) -> Vec<Lease> {
        let mut v: Vec<Lease> = self
            .groups
            .get(group)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|e| e.expired(now) && !self.ignored(group, &e.lease.holder, now))
            .map(|e| e.lease.clone())
            .collect();
        v.sort_by_key(|l| l.holder);
        v
    }

    /// Temps restant avant l'expiration du bail d'un titulaire (`None` s'il est inconnu ou déjà expiré).
    pub fn remaining(&self, group: &GroupId, holder: &PeerKey, now: Instant) -> Option<Duration> {
        let e = self.groups.get(group)?.get(holder)?;
        e.lease.ttl().checked_sub(now.saturating_duration_since(e.received)).filter(|d| !d.is_zero())
    }
}

/// Résultat du départage de deux hôtes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arbitration {
    /// Mon bail gagne : je garde la main.
    Keep,
    /// Un autre bail gagne : je rejoins sa partie.
    Yield { to: PeerKey },
}

/// Comparaison de deux versions de départ dans le graphe **local**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseOrder {
    /// La base de `a` descend de celle de `b` (ou `b` n'a pas de base et `a` en a une connue) : `a` gagne.
    AWins,
    /// Symétrique : `b` gagne.
    BWins,
    /// Deux branches : c'est une fourche (plus petite clé, fourche marquée).
    Fork,
    /// Bases égales, ou inconnues de nous : aucun avantage (plus petite clé).
    Equal,
}

/// Compare deux bases (jamais par le seul `number`).
pub fn compare_bases(a: &Option<VersionId>, b: &Option<VersionId>, graph: &VersionGraph) -> BaseOrder {
    match (a, b) {
        (Some(x), None) if graph.contains(x) => BaseOrder::AWins,
        (None, Some(y)) if graph.contains(y) => BaseOrder::BWins,
        (Some(x), Some(y)) if x != y && graph.contains(x) && graph.contains(y) => {
            if graph.is_ancestor(y, x) {
                BaseOrder::AWins
            } else if graph.is_ancestor(x, y) {
                BaseOrder::BWins
            } else {
                BaseOrder::Fork
            }
        }
        _ => BaseOrder::Equal,
    }
}

/// Départage de deux candidats : la base descendante gagne, sinon (fourche, ou bases égales) la plus petite clé.
/// Rend `(a gagne, fourche)`.
pub fn duel(
    a: (&PeerKey, &Option<VersionId>),
    b: (&PeerKey, &Option<VersionId>),
    graph: &VersionGraph,
) -> (bool, bool) {
    match compare_bases(a.1, b.1, graph) {
        BaseOrder::AWins => (true, false),
        BaseOrder::BWins => (false, false),
        BaseOrder::Fork => (a.0 < b.0, true),
        BaseOrder::Equal => (a.0 < b.0, false),
    }
}

/// Le bail `a` bat-il `b` ? D'abord la phase (un serveur prêt l'emporte sur un serveur en préparation), puis
/// [`duel`] (ascendance dans le graphe local, puis plus petite clé).
fn beats(a: &Lease, b: &Lease, graph: &VersionGraph) -> bool {
    if a.phase != b.phase {
        return a.phase == LeasePhase::Ready;
    }
    duel((&a.holder, &a.base_version), (&b.holder, &b.base_version), graph).0
}

/// Classe des baux d'un même groupe, le gagnant du départage en premier. Le résultat ne dépend pas de l'ordre
/// d'entrée (la liste est d'abord triée par clé ; à chaque rang, le meilleur reste).
pub fn rank_leases(mut leases: Vec<Lease>, graph: &VersionGraph) -> Vec<Lease> {
    leases.sort_by_key(|l| l.holder);
    leases.dedup_by_key(|l| l.holder);
    let mut out = Vec::with_capacity(leases.len());
    while !leases.is_empty() {
        let mut best = 0;
        for i in 1..leases.len() {
            if beats(&leases[i], &leases[best], graph) {
                best = i;
            }
        }
        out.push(leases.remove(best));
    }
    out
}

/// Départage mon bail et ceux annoncés par d'autres pour le même groupe (voir [`rank_leases`]). Un hôte dont le
/// serveur n'est pas encore prêt cède à tout serveur prêt, quelle que soit sa clé. Résultat indépendant de l'ordre
/// de `others`.
pub fn arbitrate(mine: &Lease, others: &[Lease], graph: &VersionGraph) -> Arbitration {
    arbitrate_marked(mine, others, graph).0
}

/// Comme [`arbitrate`], avec la **marque de fourche** : vrai si mon bail est sur une autre branche que l'un des
/// autres (à base égale, ou descendante, il n'y a pas de fourche). La session qui se termine dans ce cas est une
/// branche visible.
pub fn arbitrate_marked(mine: &Lease, others: &[Lease], graph: &VersionGraph) -> (Arbitration, bool) {
    let others: Vec<&Lease> =
        others.iter().filter(|l| l.group_id == mine.group_id && l.holder != mine.holder).collect();
    let fork = others.iter().any(|o| compare_bases(&mine.base_version, &o.base_version, graph) == BaseOrder::Fork);
    let mut all: Vec<Lease> = others.into_iter().cloned().collect();
    all.push(mine.clone());
    let verdict = match rank_leases(all, graph).first() {
        Some(w) if w.holder != mine.holder => Arbitration::Yield { to: w.holder },
        _ => Arbitration::Keep,
    };
    (verdict, fork)
}

// ---------------------------------------------------------------------------------------------------------
// Prise du bail en deux phases
// ---------------------------------------------------------------------------------------------------------

/// `LeaseClaim` : « je veux héberger ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub group_id: GroupId,
    #[serde(with = "hex_bytes")]
    pub lease_id: LeaseId,
    #[serde(with = "hex_bytes")]
    pub holder: PeerKey,
    #[serde(with = "hex_bytes")]
    pub device_id: PeerKey,
    pub base_version: Option<VersionId>,
    /// Numéro de la base (0 sans base) : redondant, contrôlé contre l'en-tête local.
    pub base_number: u64,
    pub epoch: u64,
}

impl Claim {
    /// Le claim qui précède le bail `lease` (même `lease_id`, même base, même époque).
    pub fn of(lease: &Lease) -> Self {
        Self {
            group_id: lease.group_id,
            lease_id: lease.lease_id,
            holder: lease.holder,
            device_id: lease.device_id,
            base_version: lease.base_version,
            base_number: lease.base_number,
            epoch: lease.epoch,
        }
    }

    /// Contrôle d'un claim reçu de `from` : groupe, émetteur = titulaire = appareil, membre, époque courante, base
    /// cohérente avec notre graphe.
    pub fn check_received(&self, state: &GroupState, graph: &VersionGraph, from: &PeerKey) -> Result<(), LeaseError> {
        if self.group_id != state.id {
            return Err(LeaseError::WrongGroup);
        }
        if !state.is_member(&self.holder) {
            return Err(LeaseError::NotMember);
        }
        if self.holder != *from || self.device_id != *from {
            return Err(LeaseError::SenderMismatch);
        }
        if self.epoch != state.epoch {
            return Err(LeaseError::WrongEpoch);
        }
        if self.base_version.is_none() != (self.base_number == 0) {
            return Err(LeaseError::BadBase);
        }
        if let Some(v) = self.base_version.as_ref().and_then(|b| graph.get(b)) {
            if v.header.group_id != self.group_id || v.header.number != self.base_number {
                return Err(LeaseError::BadBase);
            }
        }
        Ok(())
    }
}

/// Raison d'une fin de partie (`LeaseRelease`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReleaseReason {
    /// Fin normale : le monde est publié.
    Stopped,
    /// L'hôte cède la main à un autre membre (ou perd un départage) sans rien publier.
    Handover,
    /// Arrêt de la machine : la version est publiée au démarrage suivant.
    Shutdown,
    /// Veille, ou auto-exclusion après veille.
    Suspend,
    /// Le serveur est mort.
    Crashed { mod_hint: Option<String> },
}

/// Ce que le témoin a déjà vu : un bail, ou le claim qu'il garde comme verrou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Lease,
    Claim,
}

/// `ClaimConflict` : le bail ou le claim déjà vu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimConflict {
    pub kind: ConflictKind,
    #[serde(with = "hex_bytes")]
    pub holder: PeerKey,
    #[serde(with = "hex_bytes")]
    pub lease_id: LeaseId,
    pub base_version: Option<VersionId>,
    pub base_number: u64,
}

/// Réponse d'un témoin à un [`Claim`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimReply {
    Ack,
    Conflict(ClaimConflict),
}

impl LeaseTable {
    /// Un témoin reçoit un [`Claim`] de `from`. Réponse :
    /// * `Conflict(Lease)` si un bail valide d'un autre titulaire est déjà connu (il faut le rejoindre) ;
    /// * `Conflict(Claim)` si ce témoin garde déjà le claim d'une autre partie comme verrou (le **premier** claim
    ///   garde le verrou jusqu'au premier bail de sa partie, à défaut [`CLAIM_LOCK_TTL`]) ;
    /// * sinon il prend le verrou et répond `Ack`.
    ///
    /// Le candidat prend aussi le verrou pour lui-même ([`LeaseTable::lock_own_claim`]) : il ne peut pas acquitter un
    /// concurrent après avoir lancé son propre claim.
    pub fn claim(
        &mut self,
        state: &GroupState,
        graph: &VersionGraph,
        from: &PeerKey,
        claim: &Claim,
        now: Instant,
    ) -> Result<ClaimReply, LeaseError> {
        claim.check_received(state, graph, from)?;
        Ok(self.lock_claim(graph, claim, now).map_or(ClaimReply::Ack, ClaimReply::Conflict))
    }

    /// Le candidat verrouille son propre claim avant de l'envoyer. `Some(conflit)` : un autre bail ou claim a déjà la
    /// main sur ce PC.
    pub fn lock_own_claim(&mut self, graph: &VersionGraph, claim: &Claim, now: Instant) -> Option<ClaimConflict> {
        self.lock_claim(graph, claim, now)
    }

    fn lock_claim(&mut self, graph: &VersionGraph, claim: &Claim, now: Instant) -> Option<ClaimConflict> {
        if let Some(l) =
            rank_leases(self.active(&claim.group_id, now), graph).into_iter().find(|l| l.holder != claim.holder)
        {
            return Some(ClaimConflict {
                kind: ConflictKind::Lease,
                holder: l.holder,
                lease_id: l.lease_id,
                base_version: l.base_version,
                base_number: l.base_number,
            });
        }
        if let Some(lock) = self.locks.get(&claim.group_id) {
            let fresh = now.saturating_duration_since(lock.at) < CLAIM_LOCK_TTL;
            if fresh && lock.claim.lease_id != claim.lease_id {
                let c = &lock.claim;
                return Some(ClaimConflict {
                    kind: ConflictKind::Claim,
                    holder: c.holder,
                    lease_id: c.lease_id,
                    base_version: c.base_version,
                    base_number: c.base_number,
                });
            }
            if fresh {
                return None;
            }
        }
        self.locks.insert(claim.group_id, ClaimLock { claim: claim.clone(), at: now });
        None
    }

    /// Le candidat renonce (conflit, échec) : son verrou tombe ici.
    pub fn unlock_claim(&mut self, group: &GroupId, lease_id: &LeaseId) {
        if self.locks.get(group).is_some_and(|l| l.claim.lease_id == *lease_id) {
            self.locks.remove(group);
        }
    }

    /// Claim gardé comme verrou par ce témoin (pour les tests et le diagnostic).
    pub fn locked_claim(&self, group: &GroupId, now: Instant) -> Option<Claim> {
        self.locks.get(group).filter(|l| now.saturating_duration_since(l.at) < CLAIM_LOCK_TTL).map(|l| l.claim.clone())
    }
}

/// Majorité stricte de `members` membres.
pub fn majority(members: usize) -> usize {
    members / 2 + 1
}

/// Issue de la première phase, vue du candidat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// Les acquittements (le candidat compte pour lui-même) couvrent la majorité stricte des membres : bail **sûr**.
    Safe { acks: usize },
    /// Pas de majorité : bail **au mieux**. L'interface le dit et demande une confirmation explicite.
    BestEffort { acks: usize, needed: usize, members: usize },
    /// Un autre bail ou un claim qui l'emporte : le candidat cède (rejoindre, ou attendre).
    Conflict(ClaimConflict),
}

/// Issue d'un claim : `members` membres actifs du groupe, `remote_acks` acquittements reçus (moi exclu), `conflicts`
/// les `ClaimConflict` reçus. Un bail déjà connu d'un autre titulaire → conflit. Sinon la majorité → **sûr** (aucun
/// concurrent ne peut aussi l'avoir : les témoins n'acquittent que le premier claim). Sinon un claim concurrent qui
/// me bat par [`duel`] → conflit ; sinon **au mieux**.
pub fn claim_outcome(
    mine: &Claim,
    members: usize,
    remote_acks: usize,
    conflicts: &[ClaimConflict],
    graph: &VersionGraph,
) -> ClaimOutcome {
    if let Some(c) = conflicts.iter().filter(|c| c.kind == ConflictKind::Lease).min_by_key(|c| c.holder) {
        return ClaimOutcome::Conflict(c.clone());
    }
    let acks = remote_acks + 1;
    let needed = majority(members);
    if acks >= needed {
        return ClaimOutcome::Safe { acks };
    }
    let winner = conflicts
        .iter()
        .filter(|c| c.holder != mine.holder)
        .filter(|c| !duel((&mine.holder, &mine.base_version), (&c.holder, &c.base_version), graph).0)
        .min_by_key(|c| c.holder);
    match winner {
        Some(c) => ClaimOutcome::Conflict(c.clone()),
        None => ClaimOutcome::BestEffort { acks, needed, members },
    }
}

// ---------------------------------------------------------------------------------------------------------
// Auto-exclusion après veille
// ---------------------------------------------------------------------------------------------------------

/// Horloges injectables (tests purs de l'auto-exclusion).
pub trait Clock: Send + Sync {
    /// Horloge murale.
    fn wall(&self) -> SystemTime;
    /// Horloge monotone.
    fn mono(&self) -> Instant;
}

/// Les vraies horloges.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
    fn mono(&self) -> Instant {
        Instant::now()
    }
}

/// Horloges que l'on fait avancer à la main : `advance` avance les deux, `advance_wall` seulement la murale (veille :
/// l'horloge monotone ne compte pas le sommeil, la murale si).
#[derive(Debug)]
pub struct ManualClock {
    state: Mutex<(SystemTime, Instant)>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self { state: Mutex::new((SystemTime::now(), Instant::now())) }
    }
}

impl ManualClock {
    pub fn advance(&self, by: Duration) {
        let mut s = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        s.0 += by;
        s.1 += by;
    }
    pub fn advance_wall(&self, by: Duration) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0 += by;
    }
    pub fn rewind_wall(&self, by: Duration) {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0 -= by;
    }
}

impl Clock for ManualClock {
    fn wall(&self) -> SystemTime {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).0
    }
    fn mono(&self) -> Instant {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1
    }
}

/// Pourquoi un hôte ne doit pas renouveler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceReason {
    /// L'horloge murale et l'horloge monotone ne comptent pas le même temps (veille, horloge changée) : écart en secondes.
    ClockSkew { skew_secs: u64 },
    /// Plus de `ttl` s depuis le dernier renouvellement : notre bail a expiré chez les autres.
    Stale { elapsed_secs: u64 },
}

/// Verdict avant un renouvellement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceVerdict {
    Renew,
    /// Ne pas renouveler : une ronde `Hello` décide de la suite.
    Excluded(FenceReason),
}

/// Mémoire du dernier renouvellement d'un hôte (horloges murale et monotone).
#[derive(Debug, Clone, Copy)]
pub struct HostFence {
    wall: SystemTime,
    mono: Instant,
}

impl HostFence {
    pub fn new(clock: &dyn Clock) -> Self {
        Self { wall: clock.wall(), mono: clock.mono() }
    }

    /// Note un renouvellement.
    pub fn mark(&mut self, clock: &dyn Clock) {
        *self = Self::new(clock);
    }

    /// Écarts depuis le dernier renouvellement, en secondes : `(murale signée, monotone)`.
    pub fn gaps(&self, clock: &dyn Clock) -> (i64, u64) {
        let wall = match clock.wall().duration_since(self.wall) {
            Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX),
        };
        (wall, clock.mono().saturating_duration_since(self.mono).as_secs())
    }

    /// Faut-il renouveler ? Non si l'écart entre les deux horloges dépasse [`FENCE_SKEW`], ou si plus de
    /// [`LEASE_TTL_SECS`] s se sont écoulées (mesure monotone **ou** murale : un sommeil que la monotone ne compte pas
    /// est vu par la murale).
    pub fn check(&self, clock: &dyn Clock) -> FenceVerdict {
        let (wall, mono) = self.gaps(clock);
        let skew = wall.abs_diff(i64::try_from(mono).unwrap_or(i64::MAX));
        if skew > FENCE_SKEW.as_secs() {
            return FenceVerdict::Excluded(FenceReason::ClockSkew { skew_secs: skew });
        }
        let elapsed = mono.max(u64::try_from(wall).unwrap_or(0));
        if elapsed > u64::from(LEASE_TTL_SECS) {
            return FenceVerdict::Excluded(FenceReason::Stale { elapsed_secs: elapsed });
        }
        FenceVerdict::Renew
    }
}

/// Que faire après la ronde `Hello` d'un hôte exclu : un autre bail ou une version plus récente existe (arrêter, publier
/// la session comme branche sans bail), sinon reprendre avec un nouveau `lease_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceAction {
    StopAndFork,
    Resume,
}

/// Décision d'un hôte exclu d'après la ronde : un autre bail valide, ou un membre dont la version est plus avancée que
/// la pointe de ma partie (`tip`).
pub fn fence_action(other_leases: &[Lease], round: &ProbeRound, tip: Option<VersionPoint>) -> FenceAction {
    let newer = round.answers.iter().any(|m| m.latest > tip);
    if !other_leases.is_empty() || newer {
        FenceAction::StopAndFork
    } else {
        FenceAction::Resume
    }
}

/// Un membre joignable et la version la plus avancée qu'il dit avoir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlineMember {
    pub key: PeerKey,
    pub latest: Option<VersionPoint>,
}

/// Ronde `Hello` complète avant une décision : qui a répondu (avec sa version la plus avancée), qui est injoignable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeRound {
    pub answers: Vec<OnlineMember>,
    pub unreachable: Vec<PeerKey>,
    /// Durée de la ronde.
    pub elapsed: Duration,
}

/// Partie mal terminée d'un membre, avec son dernier point de reprise connu de nous.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UncleanLease {
    pub holder: PeerKey,
    pub last_checkpoint: Option<VersionId>,
}

/// Entrées de la décision du bouton Jouer.
#[derive(Debug, Clone)]
pub struct DecideInput {
    pub me: PeerKey,
    /// Ma tête locale (`None` : je n'ai aucune version).
    pub my_latest: Option<VersionPoint>,
    /// Baux valides connus (le mien est ignoré), le gagnant du départage en premier (voir [`rank_leases`]).
    pub leases: Vec<Lease>,
    /// Parties mal terminées connues.
    pub unclean: Vec<UncleanLease>,
    /// Membres qui ont répondu à la ronde (moi exclu ; le cas échéant ignoré).
    pub online: Vec<OnlineMember>,
    /// Membres qui n'ont pas répondu à la ronde.
    pub unreachable: Vec<PeerKey>,
    /// Une autre source joignable (gardien du réseau de relais, plus tard).
    pub other_source: bool,
    /// Je suis le seul membre du groupe : rien à attendre d'un autre.
    pub solo: bool,
}

/// Ce que fait le bouton Jouer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Une partie est en cours chez `holder` : s'y connecter.
    Join(PeerKey),
    /// Un membre a une version plus récente : la récupérer d'abord, puis redécider.
    Sync(PeerKey),
    /// Démarrer le serveur sur ce PC (annoncer le bail, attendre `CONFLICT_WAIT`, voir [`arbitrate`]).
    Host,
    /// Aucun membre ni source joignable : le bouton Jouer demande une confirmation explicite avant d'héberger seul
    /// (docs/hearth.md § 1) ; l'hébergement ne part jamais sur le seul clic.
    Blocked,
    /// La partie de `holder` ne s'est pas terminée proprement : le groupe choisit (jouer depuis son dernier
    /// point de reprise, attendre, ou reprendre depuis la dernière version connue).
    Unclean { holder: PeerKey, last_checkpoint: Option<VersionId> },
}

/// Décision au clic sur Jouer, dans cet ordre :
/// 1. un bail valide d'un autre membre : **Rejoindre** (en cas de baux concurrents, le premier de la liste, donc le
///    gagnant du départage) ;
/// 2. un membre joignable a une version plus récente que la mienne : **Synchroniser** (le plus avancé, puis la
///    plus petite clé) ;
/// 3. aucun membre ni source joignable (et groupe non solo) : **Bloqué** (héberger seul demande une confirmation) ;
/// 4. une partie mal terminée : **Unclean** (le plus petit titulaire s'il y en a plusieurs) ;
/// 5. sinon **Héberger**.
pub fn decide(input: &DecideInput) -> Decision {
    let me = input.me;
    if let Some(l) = input.leases.iter().find(|l| l.holder != me) {
        return Decision::Join(l.holder);
    }
    let online: Vec<&OnlineMember> = input.online.iter().filter(|m| m.key != me).collect();
    let newer = online
        .iter()
        .filter(|m| m.latest > input.my_latest)
        .max_by(|a, b| a.latest.cmp(&b.latest).then(b.key.cmp(&a.key)));
    if let Some(m) = newer {
        return Decision::Sync(m.key);
    }
    if online.is_empty() && !input.other_source && !input.solo {
        return Decision::Blocked;
    }
    if let Some(u) = input.unclean.iter().filter(|u| u.holder != me).min_by_key(|u| u.holder) {
        return Decision::Unclean { holder: u.holder, last_checkpoint: u.last_checkpoint };
    }
    Decision::Host
}

/// Construit les entrées de [`decide`] depuis l'état du groupe, la table des baux et le graphe des versions,
/// puis décide. `round` : la ronde `Hello` qui vient d'être faite (réponses avec la version la plus avancée annoncée, et
/// injoignables), jamais le seul cache.
pub fn decide_from(
    state: &GroupState,
    graph: &VersionGraph,
    table: &LeaseTable,
    me: &PeerKey,
    round: &ProbeRound,
    other_source: bool,
    now: Instant,
) -> Decision {
    let input = DecideInput {
        me: *me,
        my_latest: graph.latest_by_number(state).map(|v| v.header.point()),
        leases: table.ranked(&state.id, graph, now),
        unclean: table
            .unclean(&state.id, now)
            .into_iter()
            .map(|l| UncleanLease {
                holder: l.holder,
                last_checkpoint: graph.latest_checkpoint_by(state, &l.holder).map(|v| v.id()),
            })
            .collect(),
        online: round.answers.iter().filter(|m| state.is_member(&m.key)).copied().collect(),
        unreachable: round.unreachable.iter().filter(|k| state.is_member(k)).copied().collect(),
        other_source,
        solo: state.members.len() <= 1,
    };
    decide(&input)
}

#[cfg(test)]
mod tests;
