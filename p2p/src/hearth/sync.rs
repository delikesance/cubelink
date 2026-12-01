//! Hearth : publication, rapatriement et matérialisation des mondes (voir `docs/hearth.md`, § 3.2, § 4, § 5).
//!
//! Un monde est une **collection iroh-blobs** (`chemin relatif → blob BLAKE3`, racine de type `HashSeq`). Deux
//! versions partagent tous les blobs inchangés : rapatrier la suivante ne transfère que les fichiers modifiés.
//!
//! * [`WorldStore::publish_dir`] importe les fichiers d'un dossier (sans `session.lock` ni `*.tmp`, sans lien
//!   symbolique) dans le magasin et fabrique la collection. Les fichiers dont la taille et la date n'ont pas bougé
//!   depuis la dernière publication ne sont pas relus (même précaution « fichier trop récent » que `git`).
//! * [`WorldStore::fetch`] rapatrie une collection depuis un ou plusieurs pairs (reprise sur ce qui est déjà là,
//!   bascule sur le pair suivant en cas d'échec) en trois temps bornés : la liste des hachages, les noms, puis les
//!   fichiers. Chaque temps a une limite d'octets ; le total est borné par la taille signée dans l'en-tête de version.
//! * [`WorldStore::materialize`] écrit le monde dans un dossier, de façon atomique (dossier voisin puis échange).
//!
//! # Contrôle d'accès
//!
//! iroh-blobs ne sait pas autoriser « ce pair, ce blob ». Hearth ne partage donc **jamais** le magasin de
//! transfert des mondes solo : il a son **propre magasin** et son **propre ALPN** ([`HEARTH_BLOBS_ALPN`]) ; le
//! `Router` de l'application l'enregistre avec [`WorldStore::blobs_handler`]. Ce handler est branché sur un
//! `EventSender` d'iroh-blobs qui interroge, **à chaque connexion et à chaque requête**, la table des collections
//! publiées :
//!
//! * connexion refusée si le pair n'est membre d'aucun groupe qui possède une collection ici ;
//! * requête `Get` refusée si le hachage demandé n'est pas la racine d'une collection d'un groupe **dont le pair est
//!   membre** (les enfants d'une collection ne se servent que par leur racine : un blob isolé n'est jamais servi) ;
//! * requêtes `GetMany`, `Observe` et `Push` toujours refusées (le pair ne peut ni lister ni écrire).
//!
//! L'appartenance vient de [`GroupMembers`] (l'état du groupe, tenu par l'application) : un membre retiré perd
//! l'accès à sa prochaine requête. La table est reconstruite au démarrage depuis les étiquettes du magasin
//! (`hearth/<groupe>/<collection>`), qui servent aussi à protéger les blobs du ramasse-miettes : tant que
//! l'application n'a pas appelé [`WorldStore::release`], les données de la version restent.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use iroh_blobs::provider::events::EventSender;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::Hash;
use tokio::task::JoinHandle;

use super::model::GroupId;
use crate::util::lock;

mod fetch;
mod gate;
mod materialize;
mod paths;
mod publish;
#[cfg(test)]
mod tests;
mod types;
mod world;

pub use gate::GroupMembers;
use gate::{gate_loop, Index};
use paths::{check_collisions, check_names, io_err, store_err};
pub use paths::{check_world_path, collision_key, human_size, is_excluded, SyncError};
use types::ImportedFile;
pub use types::{check_incoming, FetchOptions, FetchReport, PublishedWorld};

/// Nombre maximal de fichiers d'un monde.
pub const MAX_WORLD_FILES: usize = 100_000;
/// Profondeur maximale de dossiers d'un monde (un monde Minecraft en a moins de 8).
pub const MAX_WORLD_DEPTH: usize = 32;
/// Longueur maximale d'un chemin relatif (octets).
const MAX_PATH_BYTES: usize = 512;
/// Taille maximale du blob de noms d'une collection.
const MAX_META_BYTES: u64 = 32 * 1024 * 1024;
/// Marge de progression au-delà de la taille annoncée (enveloppes des arbres de hachage).
const PROGRESS_SLACK: u64 = 1024 * 1024;
/// Taille totale maximale rapatriée par défaut (64 Gio).
pub const DEFAULT_MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;
/// Une version reçue ne peut faire plus de 3 fois la version précédente plus [`GROWTH_SLACK`] sans confirmation.
pub const GROWTH_FACTOR: u64 = 3;
/// Marge de croissance, en plus du triple de la version précédente (2 Gio).
pub const GROWTH_SLACK: u64 = 2 * 1024 * 1024 * 1024;
/// Espace libre à laisser sur le disque après un rapatriement (5 Gio).
pub const FREE_RESERVE: u64 = 5 * 1024 * 1024 * 1024;
/// Fichiers importés en parallèle.
const IMPORT_PARALLELISM: usize = 4;
/// Un fichier modifié depuis moins de 2 s peut l'être encore dans la même « tique » de l'horloge du système de
/// fichiers : il n'est pas mémorisé et sera relu à la prochaine publication.
const RACY_WINDOW: Duration = Duration::from_secs(2);
/// Délai de connexion à un pair de blobs.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Fréquence du ramasse-miettes du magasin.
const GC_INTERVAL: Duration = Duration::from_secs(10 * 60);
const TAG_PREFIX: &str = "hearth/";

// ---------------------------------------------------------------------------------------------------------
// Magasin des mondes
// ---------------------------------------------------------------------------------------------------------

/// Ce qu'on retient d'un fichier déjà importé.
#[derive(Clone)]
struct Stamp {
    size: u64,
    mtime: SystemTime,
    hash: Hash,
}

struct Inner {
    store: FsStore,
    index: Arc<Index>,
    stamps: Mutex<HashMap<PathBuf, Stamp>>,
    gate: Mutex<Option<JoinHandle<()>>>,
    events: EventSender,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(h) = lock(&self.gate).take() {
            h.abort();
        }
    }
}

/// Magasin de blobs des mondes Hearth : publie, rapatrie, matérialise, et sert aux membres seulement.
#[derive(Clone)]
pub struct WorldStore {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for WorldStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorldStore")
    }
}

fn tag_name(group: &GroupId, collection: &Hash) -> String {
    format!("{TAG_PREFIX}{}/{}", group.to_hex(), collection.to_hex())
}

fn parse_tag(name: &[u8]) -> Option<(GroupId, Hash)> {
    let s = std::str::from_utf8(name).ok()?.strip_prefix(TAG_PREFIX)?;
    let (g, h) = s.split_once('/')?;
    let hash: Hash = h.parse().ok()?;
    Some((GroupId::from_hex(g)?, hash))
}
