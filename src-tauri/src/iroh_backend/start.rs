//! Démarrage du backend : endpoint, services (amis, présence, invitations, demandes, transferts, tunnel, groupes) et routeur.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use p2p_lib::friend_proto::{self, FriendEvent, FriendService};
use p2p_lib::hearth::proto::{HearthHandler, HEARTH_ALPN, HEARTH_BLOBS_ALPN};
use p2p_lib::invite::{InviteHandler, INVITE_ALPN};
use p2p_lib::join_request::{JoinRequestEvent, JoinRequestHandler, JOIN_REQUEST_ALPN};
use p2p_lib::manifest_channel::ManifestServer;
use p2p_lib::presence::{PresenceService, PRESENCE_ALPN};
use p2p_lib::relay;
use p2p_lib::transfer::send::{Host, IrohTransport, CONTROL_ALPN};
use p2p_lib::tunnel::{HostTunnel, TunnelAuthorizer, TunnelConfig, TUNNEL_ALPN};

use super::addr::{addr_from_stored, AddrBook};
use super::fetcher::ShareState;
use super::host_policy::{HostAuthz, HostJoinPolicy};
use super::{IrohBackend, IrohOptions, MANIFEST_ALPN};
use crate::authz::FriendsAuthz;
use crate::error::user_msg;
use crate::state::{lock, AppState, EventSink};

/// Protocoles acceptés par le routeur.
fn alpns() -> Vec<Vec<u8>> {
    [
        friend_proto::ALPN,
        PRESENCE_ALPN,
        INVITE_ALPN,
        JOIN_REQUEST_ALPN,
        CONTROL_ALPN,
        iroh_blobs::ALPN,
        MANIFEST_ALPN,
        TUNNEL_ALPN,
        HEARTH_ALPN,
        HEARTH_BLOBS_ALPN,
    ]
    .iter()
    .map(|a| a.to_vec())
    .collect()
}

/// Relaie les événements « amis » à l'interface ; une acceptation part aussi sur `acc_tx` (sonde immédiate de l'ami).
fn friend_sink(emit: EventSink, acc_tx: tokio::sync::mpsc::UnboundedSender<[u8; 32]>) -> friend_proto::EventSink {
    Arc::new(move |ev| match ev {
        FriendEvent::IncomingRequest(r) => {
            if let Ok(v) = serde_json::to_value(&r) {
                emit("friend://request", v);
            }
        }
        FriendEvent::Accepted(f) => {
            emit("friend://accepted", serde_json::json!({ "public_key": f.public_key, "name": f.name }));
            if let Some(k) = hex::decode(&f.public_key).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                let _ = acc_tx.send(k);
            }
        }
        FriendEvent::RequestRemoved(k) => emit("friend://request_removed", serde_json::json!({ "public_key": k })),
        FriendEvent::Refused(k) => emit("friend://refused", serde_json::json!({ "public_key": k })),
        FriendEvent::Expired(k) => emit("friend://request_expired", serde_json::json!({ "public_key": k })),
    })
}

/// Relaie la présence des amis à l'interface et note le dernier instant où chacun a été vu.
fn presence_sink(st: &AppState) -> p2p_lib::presence::EventSink {
    let emit = st.emit.clone();
    let seen = st.last_seen.clone();
    Arc::new(move |e| {
        // En ligne ou qui vient de partir : l'ami était là à cet instant.
        seen.touch(&hex::encode(e.public_key), crate::state::now_secs());
        emit(
            "friend://presence",
            serde_json::json!({ "public_key": hex::encode(e.public_key), "presence": e.presence, "in_game": e.in_game }),
        );
    })
}

/// Adresses mémorisées lors d'une session précédente (disponibles dès la première sonde), dans l'ordre de récence.
#[allow(clippy::type_complexity)]
fn stored_addrs(st: &AppState) -> (Vec<(String, Vec<SocketAddr>)>, Vec<(String, EndpointAddr)>) {
    let _ = st.friends.prune_friend_addrs();
    let saved = st.friends.list_friend_addrs().unwrap_or_default();
    // L'ordre de récence mémorisé en base (la plus récente en tête) est repris tel quel.
    let stored_order =
        saved.iter().map(|(k, p)| (k.clone(), p.addrs.iter().filter_map(|a| a.parse().ok()).collect())).collect();
    let stored = saved.into_iter().filter_map(|(k, p)| addr_from_stored(&k, &p).map(|a| (k, a))).collect();
    (stored_order, stored)
}

/// Invitations reçues : file en mémoire de l'état (référence faible : le backend vit dans l'état).
fn invite_sink(st: &Arc<AppState>) -> p2p_lib::invite::InviteSink {
    let weak_st = Arc::downgrade(st);
    Arc::new(move |key, msg| {
        if let Some(st) = weak_st.upgrade() {
            st.invite_received(&hex::encode(key), msg);
        }
    })
}

/// Demandes à rejoindre reçues : file de l'état + événements `friend://join_request(s)`.
fn join_sink(st: &Arc<AppState>) -> p2p_lib::join_request::JoinRequestSink {
    let weak_st = Arc::downgrade(st);
    Arc::new(move |ev| {
        if let Some(st) = weak_st.upgrade() {
            match ev {
                JoinRequestEvent::Received(k) => st.join_request_received(&hex::encode(k)),
                JoinRequestEvent::Ended(k) => st.join_request_ended(&hex::encode(k)),
            }
        }
    })
}

/// Serveur de manifestes : manifestes de l'hôte courant et des modpacks de groupe.
fn manifest_server(
    st: &AppState,
    authz: &Arc<FriendsAuthz>,
    share: &Arc<ShareState>,
    packs: Arc<crate::hearth_pack_serve::GroupPacks>,
) -> ManifestServer {
    let share_for_manifest: Arc<dyn Fn() -> bool + Send + Sync> = {
        let settings = st.settings.clone();
        Arc::new(move || lock(&settings).share_mods)
    };
    let manifest_srv = ManifestServer::new(Arc::new(HostAuthz {
        authz: authz.clone(),
        share_mods: share_for_manifest,
        share: share.clone(),
    }));
    manifest_srv.set_group_source(Arc::new(crate::hearth_pack_serve::GroupPackServer(packs)));
    manifest_srv
}

/// Branche le runtime des groupes sur le réseau, et fait passer un serveur qui s'arrête tout seul par la fin de partie.
fn attach_hearth(
    st: &Arc<AppState>,
    endpoint: &Endpoint,
    peers: &Arc<Mutex<HashMap<String, EndpointAddr>>>,
    world: p2p_lib::hearth::sync::WorldStore,
) {
    let hearth = st.hearth.clone();
    let addr_peers = peers.clone();
    let addr_of: crate::hearth::AddrOf = Arc::new(move |k| {
        if let Some(a) = lock(&addr_peers).get(&hex::encode(k)) {
            return Some(a.clone());
        }
        EndpointId::from_bytes(k).ok().map(EndpointAddr::new)
    });
    hearth.attach(crate::hearth::HearthNet { endpoint: endpoint.clone(), addr_of }, world);
    // Un serveur de groupe qui s'arrête tout seul (plantage) passe par la même fin de partie qu'un arrêt demandé :
    // publication, bail relâché, partage fermé, accès retiré, état de lancement remis à zéro.
    let app = Arc::downgrade(st);
    hearth.set_end_hook(Arc::new(move |gid| {
        let app = app.clone();
        Box::pin(async move {
            if let Some(st) = app.upgrade() {
                st.hearth_stop_inner(gid).await;
            }
        })
    }));
}

/// Les adresses de l'appareil changent (réseau, IPv6, adresse ouverte sur la box quelques secondes après le
/// démarrage) : `friend://code_changed` dit à l'écran du code ami de le redemander.
fn spawn_code_watch(endpoint: Endpoint, emit: EventSink) {
    let ep = endpoint;
    tokio::spawn(async move {
        use iroh::Watcher as _;
        let mut w = ep.watch_addr();
        loop {
            tokio::select! {
                _ = ep.closed() => break,
                r = w.updated() => {
                    if r.is_err() {
                        break;
                    }
                    emit("friend://code_changed", serde_json::json!({}));
                }
            }
        }
    });
}

/// Une acceptation (nous étions demandeur) : sonde l'ami tout de suite.
fn spawn_accept_probe(be: &Arc<IrohBackend>, mut acc_rx: tokio::sync::mpsc::UnboundedReceiver<[u8; 32]>) {
    let weak = Arc::downgrade(be);
    tokio::spawn(async move {
        while let Some(k) = acc_rx.recv().await {
            let Some(be) = weak.upgrade() else { break };
            let p = be.presence.clone();
            tokio::spawn(async move {
                p.probe_now(k).await;
            });
        }
    });
}

/// Ouvre l'endpoint Iroh avec la clé de l'identité, sur le port UDP fixe de l'appareil.
async fn open_endpoint(st: &AppState, opts: &IrohOptions) -> std::result::Result<Endpoint, String> {
    let secret = SecretKey::from_bytes(&st.identity.secret_bytes());
    // Port UDP fixe (choisi au premier lancement) : les adresses mémorisées par les amis ne se périment plus à chaque
    // démarrage ; occupé, repli sur un port libre.
    let port = relay::load_or_pick_port(&st.paths.p2p);
    relay::build_endpoint_with(secret, alpns(), Some(port), opts.lookup.clone()).await.map_err(|e| user_msg(&e))
}

/// Modpacks des serveurs de groupe, servis aux membres même sans partie partagée (« Installer le modpack »).
fn group_packs(st: &AppState) -> Arc<crate::hearth_pack_serve::GroupPacks> {
    crate::hearth_pack_serve::GroupPacks::new(
        st.hearth.clone(),
        st.instances.clone(),
        st.paths.p2p.join("share-snapshot"),
    )
}

/// Annonce aux amis qu'un jeu tourne ici (relu à chaque sonde) : « Demander à rejoindre » n'a de sens que pour un ami en jeu.
/// Référence faible : l'état de l'application possède ce backend.
fn in_game_source(st: &Arc<AppState>) -> Arc<dyn Fn() -> bool + Send + Sync> {
    let weak = Arc::downgrade(st);
    // « En jeu » = un jeu tourne OU je partage une partie (c'est ce que `friend_join_request` exige de l'hôte ; un partage peut
    // exister sans jeu enregistré, par exemple partage de fichiers seul).
    Arc::new(move || {
        weak.upgrade().is_some_and(|s| lock(&s.game).is_some() || lock(&s.host).as_ref().is_some_and(|h| h.sharing))
    })
}

/// Carnet d'adresses des pairs, alimenté par la présence et par les demandes d'ami acceptées.
fn address_book(
    st: &AppState,
    stored_order: Vec<(String, Vec<SocketAddr>)>,
    peers: &Arc<Mutex<HashMap<String, EndpointAddr>>>,
    presence: &Arc<PresenceService>,
    transport: &Arc<IrohTransport>,
    friends_svc: &FriendService,
) -> AddrBook {
    let order: Arc<Mutex<HashMap<String, Vec<SocketAddr>>>> = Arc::new(Mutex::new(stored_order.into_iter().collect()));
    let book = AddrBook {
        peers: peers.clone(),
        order,
        presence: Arc::downgrade(presence),
        transport: transport.clone(),
        db: st.friends.clone(),
    };
    let sink_book = book.clone();
    let friend_book = book.clone();
    presence.set_addr_sink(Arc::new(move |a| sink_book.remember(a)));
    // Demandeur accepté : son adresse est retenue avant la réponse d'acceptation.
    friends_svc.set_addr_sink(Arc::new(move |a| friend_book.remember(a)));
    book
}

impl IrohBackend {
    pub async fn start(st: &Arc<AppState>, opts: IrohOptions) -> std::result::Result<Arc<Self>, String> {
        let endpoint = open_endpoint(st, &opts).await?;
        // Sans relais, Iroh n'ouvre pas de port sur la box : on le fait toujours (sauf dans les tests, `opts.portmap`).
        let portmap = opts.portmap.then(|| p2p_lib::portmap::DirectPortmap::spawn(endpoint.clone())).flatten();

        let settings = st.settings.clone();
        let share_mods: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || lock(&settings).share_mods);
        let authz = Arc::new(FriendsAuthz::new(st.friends.clone(), share_mods, st.access.clone()));
        let share = Arc::new(ShareState::default());

        // Amis.
        let (acc_tx, acc_rx) = tokio::sync::mpsc::unbounded_channel::<[u8; 32]>();
        let friends_svc = FriendService::attach(
            endpoint.clone(),
            st.identity.clone(),
            st.friends.clone(),
            friend_sink(st.emit.clone(), acc_tx),
            opts.friend.clone(),
        )
        .map_err(|e| user_msg(&e))?;
        friends_svc.set_code_token(st.code_token());

        // Présence.
        let (stored_order, stored) = stored_addrs(st);
        let presence = Arc::new(PresenceService::start_with_addrs(
            endpoint.clone(),
            authz.clone(),
            presence_sink(st),
            opts.presence,
            stored.iter().map(|(_, a)| a.clone()).collect(),
        ));
        // Annonce aux amis qu'un jeu tourne ici (relu à chaque sonde) : « Demander à rejoindre » n'a de sens que pour un ami en jeu.
        // Référence faible : l'état de l'application possède ce backend.
        presence.set_in_game_source(in_game_source(st));

        // Un transport (magasin de blobs partagé hôte/invité) ; ses handlers lisent l'hôte courant à chaque requête.
        let transport = Arc::new(
            IrohTransport::new(endpoint.clone(), st.paths.p2p.join("guest-blobs")).await.map_err(|e| user_msg(&e))?,
        );
        // Modpacks des serveurs de groupe, servis aux membres même sans partie partagée (« Installer le modpack »).
        let packs = group_packs(st);
        let (sh, gp) = (share.clone(), packs.clone());
        let (control, blobs) = transport.handlers_multi(Arc::new(move || {
            let mut hosts: Vec<Arc<Host>> = sh.current().into_iter().collect();
            hosts.extend(gp.hosts());
            hosts
        }));
        let manifest_srv = manifest_server(st, &authz, &share, packs);
        let tunnel_authz: Arc<dyn TunnelAuthorizer> = authz.clone();
        let tunnel = HostTunnel::attach(tunnel_authz, TunnelConfig::default());
        let peers: Arc<Mutex<HashMap<String, EndpointAddr>>> = Arc::new(Mutex::new(stored.iter().cloned().collect()));
        for (_, a) in &stored {
            transport.add_peer(a.clone());
        }
        let book = address_book(st, stored_order, &peers, &presence, &transport, &friends_svc);
        let invite_handler = InviteHandler::new(authz.clone(), invite_sink(st));
        let join_policy = Arc::new(HostJoinPolicy { share: share.clone(), authz: authz.clone() });
        let join_requests = JoinRequestHandler::new(authz.clone(), join_policy, join_sink(st));
        // Serveurs de groupe : protocole `cubelink/hearth/1` et blobs des mondes (magasin dédié, accès réservé aux membres).
        let hearth = st.hearth.clone();
        let world = p2p_lib::hearth::sync::WorldStore::open(st.paths.root.join("hearth").join("blobs"), hearth.clone())
            .await
            .map_err(|e| e.to_string())?;
        let hearth_handler = HearthHandler::new(endpoint.clone(), hearth.clone());
        let router = Router::builder(endpoint.clone())
            .accept(friend_proto::ALPN, friends_svc.handler())
            .accept(PRESENCE_ALPN, presence.handler())
            .accept(INVITE_ALPN, invite_handler)
            .accept(JOIN_REQUEST_ALPN, join_requests.clone())
            .accept(CONTROL_ALPN, control)
            .accept(iroh_blobs::ALPN, blobs)
            .accept(MANIFEST_ALPN, manifest_srv.handler())
            .accept(TUNNEL_ALPN, tunnel.handler())
            .accept(HEARTH_ALPN, hearth_handler)
            .accept(HEARTH_BLOBS_ALPN, world.blobs_handler())
            .spawn();
        attach_hearth(st, &endpoint, &peers, world);
        spawn_code_watch(endpoint.clone(), st.emit.clone());

        let be = Arc::new_cyclic(|me| Self {
            portmap,
            endpoint,
            router,
            friends_svc,
            friends_db: st.friends.clone(),
            presence: presence.clone(),
            transport,
            share,
            manifest_srv,
            tunnel,
            peers,
            book,
            guest_tunnel: tokio::sync::Mutex::new(None),
            tunnel_watch: std::sync::Mutex::new(None),
            emit: st.emit.clone(),
            instances: st.instances.clone(),
            store: st.store.clone(),
            store_root: st.paths.store.clone(),
            settings: st.settings.clone(),
            authz,
            join_requests,
            hearth: st.hearth.clone(),
            opts,
            cut_at: Arc::default(),
            snap_root: st.paths.p2p.join("share-snapshot"),
            current_share: Mutex::new(None),
            resharing: AtomicBool::new(false),
            me: me.clone(),
        });
        spawn_accept_probe(&be, acc_rx);
        Ok(be)
    }
}
