//! Backend P2P réel (tâches INT / INT2) : UN `Endpoint` iroh, UN `Router`.
//!
//! Décisions :
//! - Endpoint créé par `relay::build_endpoint_with` avec la clé de `Identity::secret_bytes()` : aucun relais (#55).
//!   Découverte : DHT Mainline en production, dossier partagé en mode test (`IrohOptions::lookup`). Le port UDP est
//!   ouvert sur la box par `portmap::DirectPortmap` (UPnP / NAT-PMP / PCP). Le code ami ne porte que la clé.
//! - Le Router enregistre, tous fournis par p2p : ami, présence, contrôle de transfert + blobs
//!   (`IrohTransport::handlers_dynamic`, hôte courant lu à chaque requête), manifeste (`ManifestServer`)
//!   et tunnel (`HostTunnel::attach/handler`).
//! - `unknown_mods` : le manifeste porte le sha1 des jars (revendication de l'hôte, vérifiée à la réception par
//!   p2p). `JoinPlan.unknown_mods` est calculé AVANT téléchargement (`find_unknown_from_manifest`) ; les jars
//!   non vérifiables vont dans `unknown_unchecked`. `P2pBackend::find_unknown_mods` (sha1 locaux des jars
//!   reçus) reste la re-vérification locale après réception.

mod addr;
mod fetcher;
mod host_policy;
mod lifecycle;
mod net_test;
mod options;
mod p2p_impl;
mod peers;
mod sharing;
mod start;
#[cfg(test)]
mod tests;
mod tunnels;
mod watchdog;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_lib::types::Settings;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr};
use p2p_lib::friend_proto::FriendService;
use p2p_lib::friends_db::FriendsDb;
use p2p_lib::join_request::JoinRequestHandler;
use p2p_lib::manifest_channel::ManifestServer;
use p2p_lib::presence::PresenceService;
use p2p_lib::transfer::send::IrohTransport;
use p2p_lib::tunnel::{GuestTunnel, HostTunnel};

use crate::authz::FriendsAuthz;
use crate::error::sanitize;
use crate::state::{AppState, EventSink};
use addr::AddrBook;
use fetcher::ShareState;

pub use addr::{addr_from_stored, merge_ips};
pub use net_test::public_addr_flags;
pub use options::{IrohOptions, ManifestUnknownFn, UnknownFn, DEFAULT_INACTIVITY, DEFAULT_STALL_RETRY};
pub use p2p_lib::manifest_channel::MANIFEST_ALPN;
pub use watchdog::{inactivity_message, run_with_watchdog, Activity};

pub const REACH_TIMEOUT: Duration = Duration::from_secs(8);

// ---------- le backend ----------

pub struct IrohBackend {
    endpoint: Endpoint,
    router: Router,
    friends_svc: FriendService,
    /// Base des amis, fermée à l'arrêt : libère `friends.db` même si des tâches de fond gardent encore un `Arc`.
    friends_db: Arc<FriendsDb>,
    presence: Arc<PresenceService>,
    transport: Arc<IrohTransport>,
    share: Arc<ShareState>,
    manifest_srv: ManifestServer,
    tunnel: HostTunnel,
    peers: Arc<Mutex<HashMap<String, EndpointAddr>>>,
    book: AddrBook,
    guest_tunnel: tokio::sync::Mutex<Option<GuestTunnel>>,
    /// Tâche qui relaie `tunnel://state` pour le tunnel invité ouvert (annulée avant sa fermeture).
    tunnel_watch: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    emit: EventSink,
    instances: Arc<core_lib::instance::InstanceStore>,
    store: Arc<core_lib::store::index::StoreIndex>,
    store_root: PathBuf,
    settings: Arc<Mutex<Settings>>,
    authz: Arc<FriendsAuthz>,
    join_requests: JoinRequestHandler,
    hearth: Arc<crate::hearth::HearthRuntime>,
    opts: IrohOptions,
    cut_at: Arc<Mutex<Option<usize>>>,
    /// Dossier des instantanés de config servis (un sous-dossier par instance partagée).
    snap_root: PathBuf,
    /// Instance actuellement partagée (pour recalculer son manifeste si un fichier dérive).
    current_share: Mutex<Option<String>>,
    resharing: AtomicBool,
    /// Port ouvert sur la box par nous (sans relais, Iroh ne le fait pas lui-même). Tenu tant que le backend vit.
    portmap: Option<p2p_lib::portmap::DirectPortmap>,
    me: std::sync::Weak<IrohBackend>,
}

fn net_err(e: impl std::fmt::Display) -> String {
    sanitize(&e.to_string())
}

/// Crée l'état complet avec ce backend réel (production et tests d'intégration).
pub async fn start_app(
    root: &std::path::Path,
    emit: EventSink,
    opts: IrohOptions,
) -> std::result::Result<(Arc<AppState>, Arc<IrohBackend>), String> {
    let st = Arc::new(AppState::new(root, emit, Arc::new(crate::p2p_backend::UnavailableBackend))?);
    let be = IrohBackend::start(&st, opts).await?;
    st.set_backend(be.clone());
    Ok((st, be))
}
