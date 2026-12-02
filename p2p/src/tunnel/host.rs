//! Côté hôte : exposition du monde LAN aux pairs autorisés (limites par pair, refus explicites).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::Endpoint;
use tokio::net::TcpStream;
use tokio::sync::{watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

use super::relay::{relay, ConnGuard};
use super::{Counters, TunnelAuthorizer, TunnelConfig, TunnelStats, AUTHZ_RECHECK, TUNNEL_ALPN};

/// Connexions ouvertes par pair (clé publique) : le compteur monte à l'acceptation d'un flux et redescend quand
/// le [`PeerPermit`] est abandonné (fin du relais, ou tâche annulée à la fermeture de la connexion).
type PerPeer = Arc<std::sync::Mutex<std::collections::HashMap<[u8; 32], usize>>>;

/// Place d'un pair parmi ses `max_per_peer` connexions.
struct PeerPermit {
    map: PerPeer,
    peer: [u8; 32],
}

impl PeerPermit {
    fn acquire(map: &PerPeer, peer: [u8; 32], max: usize) -> Option<PeerPermit> {
        let mut m = crate::util::lock(map);
        let n = m.entry(peer).or_insert(0);
        if *n >= max {
            if *n == 0 {
                m.remove(&peer);
            }
            return None;
        }
        *n += 1;
        Some(PeerPermit { map: map.clone(), peer })
    }
}

impl Drop for PeerPermit {
    fn drop(&mut self) {
        let mut m = crate::util::lock(&self.map);
        if let Some(n) = m.get_mut(&self.peer) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.peer);
            }
        }
    }
}

// ---------------------------------------------------------------- hôte

/// État partagé de l'hôte (boucle d'acceptation propre ou handler de `Router`).
pub(super) struct HostCore {
    /// Port du monde LAN ; 0 = rien de partagé (connexions refusées).
    port: AtomicU16,
    authorizer: Arc<dyn TunnelAuthorizer>,
    cfg: TunnelConfig,
    sem: Arc<Semaphore>,
    pub(super) per_peer: PerPeer,
    counters: Arc<Counters>,
    /// Passe à `true` à l'arrêt : les connexions servies par un `Router` sont alors fermées.
    stop: watch::Sender<bool>,
}

/// Côté hôte : accepte les pairs autorisés et relaie leurs flux vers le monde local.
///
/// Deux modes : [`HostTunnel::start`] consomme `endpoint.accept()` (endpoint dédié) ;
/// [`HostTunnel::attach`] + [`HostTunnel::handler`] s'enregistre dans un `Router` partagé.
pub struct HostTunnel {
    pub(super) task: Option<JoinHandle<()>>,
    pub(super) core: Arc<HostCore>,
}

impl HostTunnel {
    pub fn start(endpoint: Endpoint, world_port: u16, authorizer: Arc<dyn TunnelAuthorizer>) -> Result<Self> {
        Self::start_with_config(endpoint, world_port, authorizer, TunnelConfig::default())
    }

    pub fn start_with_config(
        endpoint: Endpoint,
        world_port: u16,
        authorizer: Arc<dyn TunnelAuthorizer>,
        cfg: TunnelConfig,
    ) -> Result<Self> {
        if world_port == 0 {
            return Err(anyhow!("port du monde invalide"));
        }
        let mut me = Self::attach(authorizer, cfg);
        me.set_world_port(world_port);
        let core = me.core.clone();
        me.task = Some(tokio::spawn(async move {
            let mut conns = JoinSet::new();
            loop {
                tokio::select! {
                    inc = endpoint.accept() => {
                        let Some(inc) = inc else { break };
                        conns.spawn(host_conn(inc, core.clone()));
                    }
                    Some(_) = conns.join_next(), if !conns.is_empty() => {}
                }
            }
        }));
        Ok(me)
    }

    /// Sans boucle d'acceptation : l'application enregistre [`HostTunnel::handler`] dans son
    /// `Router` sous [`TUNNEL_ALPN`]. Tant que [`HostTunnel::set_world_port`] n'a pas fourni un
    /// port, toute connexion est refusée (« rien n'est partagé »).
    pub fn attach(authorizer: Arc<dyn TunnelAuthorizer>, cfg: TunnelConfig) -> Self {
        let (stop, _) = watch::channel(false);
        let core = Arc::new(HostCore {
            port: AtomicU16::new(0),
            authorizer,
            cfg,
            sem: Arc::new(Semaphore::new(cfg.max_connections)),
            per_peer: Arc::default(),
            counters: Arc::new(Counters::default()),
            stop,
        });
        Self { task: None, core }
    }

    /// Change le port du monde exposé (0 : ne plus rien exposer pour les NOUVELLES connexions).
    pub fn set_world_port(&self, port: u16) {
        self.core.port.store(port, Ordering::SeqCst);
    }

    /// Handler pour un `Router` externe (`.accept(TUNNEL_ALPN, tunnel.handler())`) : mêmes
    /// contrôles et mêmes compteurs que le mode `start`.
    pub fn handler(&self) -> TunnelHandler {
        TunnelHandler { core: self.core.clone() }
    }

    pub fn stats(&self) -> TunnelStats {
        self.core.counters.snapshot(&self.core.sem, self.core.cfg.max_connections)
    }

    /// Arrête tout : ferme les connexions des pairs et abandonne les relais.
    pub async fn stop(mut self) {
        let _ = self.core.stop.send(true);
        if let Some(t) = self.task.as_mut() {
            t.abort();
            let _ = t.await;
        }
    }
}

impl Drop for HostTunnel {
    fn drop(&mut self) {
        let _ = self.core.stop.send(true);
        if let Some(t) = &self.task {
            t.abort();
        }
    }
}

/// `ProtocolHandler` du tunnel hôte, à enregistrer sous [`TUNNEL_ALPN`] dans un `Router`.
#[derive(Clone)]
pub struct TunnelHandler {
    core: Arc<HostCore>,
}

impl std::fmt::Debug for TunnelHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TunnelHandler")
    }
}

impl ProtocolHandler for TunnelHandler {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        serve_conn(self.core.clone(), conn).await;
        Ok(())
    }
}

async fn host_conn(incoming: iroh::endpoint::Incoming, core: Arc<HostCore>) {
    let Ok(accepting) = incoming.accept() else { return };
    let Ok(Ok(conn)) = timeout(core.cfg.connect_timeout, accepting).await else { return };
    if conn.alpn() != TUNNEL_ALPN {
        conn.close(1u32.into(), b"denied");
        core.counters.rejected.fetch_add(1, Ordering::Relaxed);
        return;
    }
    serve_conn(core, conn).await;
}

/// Code de fermeture annoncé à un pair refusé : la raison donnée par l'autorisation (pas ami, pas invité...), et
/// `CLOSE_DENIED` pour un pair que l'autorisation laisse passer (hôte arrêté).
fn denial_code(core: &HostCore, peer: &[u8; 32]) -> u32 {
    if core.authorizer.is_allowed(peer) {
        return crate::reach::CLOSE_DENIED;
    }
    core.authorizer.denial(peer).close_code().unwrap_or(crate::reach::CLOSE_DENIED)
}

/// Sert une connexion déjà établie sur `TUNNEL_ALPN` : autorisation, puis un flux = un TCP local.
async fn serve_conn(core: Arc<HostCore>, conn: Connection) {
    let _guard = ConnGuard(conn.clone());
    let port = core.port.load(Ordering::SeqCst);
    if !*core.stop.borrow() && port == 0 && core.authorizer.is_allowed(conn.remote_id().as_bytes()) {
        // Ami autorisé mais aucun monde ouvert : raison distincte (annoncée à l'invité).
        conn.close(crate::reach::CLOSE_NOT_SHARED.into(), b"not shared");
        core.counters.rejected.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if port == 0 || *core.stop.borrow() || !core.authorizer.is_allowed(conn.remote_id().as_bytes()) {
        conn.close(denial_code(&core, conn.remote_id().as_bytes()).into(), b"denied");
        core.counters.rejected.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let (cfg, sem, counters) = (core.cfg, core.sem.clone(), core.counters.clone());
    let mut stop = core.stop.subscribe();
    let world = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let peer = *conn.remote_id().as_bytes();
    core.authorizer.admitted(&peer);
    let mut streams = JoinSet::new();
    let mut recheck = tokio::time::interval(AUTHZ_RECHECK);
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stop.wait_for(|s| *s) => break,
            // Révocation : un pair retiré (membre exclu, invité annulé, ami supprimé) perd sa connexion et ses flux
            // en cours, sans attendre son prochain flux. Fermer la connexion abandonne aussi les relais TCP.
            _ = recheck.tick() => {
                if !core.authorizer.is_allowed(&peer) {
                    conn.close(denial_code(&core, &peer).into(), b"revoked");
                    core.counters.rejected.fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
            s = conn.accept_bi() => {
                let Ok((mut send, mut recv)) = s else { break };
                // Chaque nouveau flux (un TCP vers le serveur) est revérifié : jamais d'accès après révocation.
                if !core.authorizer.is_allowed(&peer) {
                    let code = denial_code(&core, &peer);
                    let _ = send.reset(code.into());
                    let _ = recv.stop(code.into());
                    conn.close(code.into(), b"revoked");
                    core.counters.rejected.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                // Limite du pair d'abord (il ne consomme alors aucun permis global), puis limite globale. Un refus ne
                // touche que ce flux : la connexion et les autres flux du pair continuent. Le code CLOSE_FULL
                // permet à l'invité de dire « serveur plein » plutôt que d'afficher une déconnexion muette.
                let full = |send: &mut iroh::endpoint::SendStream, recv: &mut iroh::endpoint::RecvStream| {
                    counters.rejected.fetch_add(1, Ordering::Relaxed);
                    let _ = send.reset(crate::reach::CLOSE_FULL.into());
                    let _ = recv.stop(crate::reach::CLOSE_FULL.into());
                };
                let Some(peer_permit) = PeerPermit::acquire(&core.per_peer, peer, cfg.max_per_peer) else {
                    full(&mut send, &mut recv);
                    continue;
                };
                let Ok(permit) = sem.clone().try_acquire_owned() else {
                    full(&mut send, &mut recv);
                    continue;
                };
                counters.total.fetch_add(1, Ordering::Relaxed);
                let counters = counters.clone();
                streams.spawn(async move {
                    let (_permit, _peer_permit) = (permit, peer_permit);
                    match timeout(cfg.connect_timeout, TcpStream::connect(world)).await {
                        Ok(Ok(tcp)) => relay(tcp, send, recv, cfg, &counters).await,
                        _ => {
                            let _ = send.reset(3u32.into());
                            let _ = recv.stop(3u32.into());
                        }
                    }
                });
            }
            Some(_) = streams.join_next(), if !streams.is_empty() => {}
        }
    }
}

// ---------------------------------------------------------------- invité
