//! Hearth : file d'envoi persistante des versions (voir `docs/hearth.md`, § 7 « Envoi des versions »).
//!
//! Chaque version produite ici (point de reprise, fin de partie) entre dans l'`Outbox`, un dossier de fichiers
//! `<id de version>.json` écrits de façon atomique : la file **survit au redémarrage**. [`Outbox::drain`] pousse
//! chaque entrée vers les cibles joignables ([`Replica`]) :
//!
//! * une cible **membre** accepte quand elle a l'en-tête *et* tout le contenu (`Stored`) : l'entrée quitte la file
//!   quand `min(2, autres membres)` membres ont accepté (les accusés s'accumulent d'un passage à l'autre, sur
//!   disque) ; les autres rattrapent auprès d'eux ou de nous ;
//! * les cibles sont **indépendantes** : un membre lent ou en panne ne retarde ni les autres entrées ni la
//!   confirmation d'un autre membre, et ses remises encore en cours sont abandonnées dès que le quorum est atteint ;
//! * un membre peut **refuser** définitivement (`PushError::refused`, par exemple une version trop grosse
//!   d'un coup) : il n'est plus retenté, et si le quorum devient impossible l'entrée passe en `failed` : elle reste en
//!   file et épinglée (le destinataire pourra la tirer chez nous) mais n'est plus poussée ;
//! * à l'ajout, un point de reprise remplace ceux de la même lignée encore en file ([`Outbox::enqueue`]) ;
//! * une cible **gardien** (réseau de relais, plus tard) reçoit l'entrée mais ne la retire pas : seule la remise à
//!   un membre libère la file. On retient à quels gardiens l'entrée est déjà partie pour ne pas la renvoyer ;
//! * aucune cible joignable : l'entrée reste, et part dès qu'un membre apparaît (l'application rappelle `drain`, ou
//!   laisse tourner [`Outbox::spawn_drain_loop`], et appelle [`Outbox::wake`] quand la présence change).
//!
//! L'application garde les blobs des entrées en file : [`Outbox::pinned_collections`] liste les collections à ne
//! jamais libérer (`WorldStore::release`) tant qu'elles sont en file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::Notify;

use super::version::VersionId;
use crate::util::lock;

/// Entrées au plus dans la file (au-delà, `enqueue` refuse : mieux vaut le dire que perdre une version).
pub const MAX_ENTRIES: usize = 1_000;
/// Taille maximale d'un fichier d'entrée relu.
const MAX_ENTRY_BYTES: u64 = 64 * 1024;
/// Délai maximal d'une remise à une cible (l'entrée reste en file et sera reproposée au tour suivant).
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Délai par défaut pour qu'un membre rapatrie une version entière.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Intervalle entre deux questions « as-tu tout ? ».
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Entrées poussées en même temps (au-delà, elles attendent : la bande passante du membre est partagée).
const MAX_PARALLEL_ENTRIES: usize = 4;
/// Préfixe de la raison d'un refus définitif, dans `Response::Rejected` à une question `HaveVersion`.
pub const REFUSED_PREFIX: &str = "refused:";

mod drain;
mod member;
mod queue;
#[cfg(test)]
mod tests;
mod types;

pub use drain::DrainTask;
pub use member::MemberReplica;
pub use types::{DrainReport, MemberFn, OthersFn, OutboxEntry, OutboxError, PushError, Replica, ReplicaKind};

/// Ce qu'un passage a fait d'une entrée.
#[derive(Default)]
pub(super) struct EntryOutcome {
    delivered: bool,
    failures: Vec<(VersionId, String, String)>,
}

/// File d'envoi persistante.
pub struct Outbox {
    dir: PathBuf,
    entries: Mutex<BTreeMap<VersionId, OutboxEntry>>,
    others: Mutex<Option<OthersFn>>,
    members: Mutex<Option<MemberFn>>,
    drain_lock: tokio::sync::Mutex<()>,
    wake: Notify,
    skipped: Vec<String>,
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Outbox({} entrées)", lock(&self.entries).len())
    }
}
