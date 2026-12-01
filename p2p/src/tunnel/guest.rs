//! Côté invité : port local éphémère relayé vers l'hôte, avec reconnexion automatique.

use std::net::Ipv4Addr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointAddr};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;

use super::relay::relay;
use super::{Counters, PathKind, TunnelConfig, TunnelStats, SETTLE, TUNNEL_ALPN};
use crate::reach::Reach;

/// État de la liaison invité -> hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    /// Connexion établie.
    Ok,
    /// Connexion perdue : reconnexion en cours (le port local reste le même).
    Reconnecting,
    /// Reconnexion impossible dans le délai (hôte parti ou refus) : le tunnel est inutilisable.
    Lost,
}

impl TunnelState {
    /// Nom stable pour l'événement `tunnel://state`.
    pub fn as_str(self) -> &'static str {
        match self {
            TunnelState::Ok => "ok",
            TunnelState::Reconnecting => "reconnecting",
            TunnelState::Lost => "lost",
        }
    }
}

/// Connexion à l'hôte (une seule tentative) : « hors ligne » si injoignable, raison précise s'il refuse.
async fn dial(endpoint: &Endpoint, host: &EndpointAddr, wait: Duration) -> Result<Connection> {
    let conn = match timeout(wait, endpoint.connect(host.clone(), TUNNEL_ALPN)).await {
        Ok(Ok(c)) => c,
        _ => return Err(anyhow::Error::new(Reach::Offline)),
    };
    // L'hôte qui refuse ferme tout de suite avec un code : on l'attend brièvement pour renvoyer la vraie raison.
    if timeout(SETTLE, conn.closed()).await.is_ok() {
        return Err(match Reach::from_conn(&conn) {
            Some(r) => anyhow::Error::new(r),
            None => anyhow!("l'hôte a fermé la connexion"),
        });
    }
    Ok(conn)
}

struct GuestShared {
    conn: std::sync::Mutex<Connection>,
    state: tokio::sync::watch::Sender<TunnelState>,
}

impl GuestShared {
    fn conn(&self) -> Connection {
        crate::util::lock(&self.conn).clone()
    }
}

/// Reconnexion avec attente croissante (0 s, 0,5 s, 1 s, 2 s, ...) dans la limite de `reconnect_budget`.
/// Abandonne tout de suite si l'hôte REFUSE (raison explicite) plutôt que d'être injoignable.
async fn redial(endpoint: &Endpoint, host: &EndpointAddr, cfg: &TunnelConfig) -> Option<Connection> {
    let deadline = tokio::time::Instant::now() + cfg.reconnect_budget;
    let mut pause = Duration::ZERO;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        tokio::time::sleep(pause.min(left)).await;
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match dial(endpoint, host, left.min(cfg.connect_timeout)).await {
            Ok(c) => return Some(c),
            Err(e) if e.downcast_ref::<Reach>().is_some_and(|r| *r != Reach::Offline) => return None,
            Err(_) => {}
        }
        pause = if pause.is_zero() { Duration::from_millis(500) } else { (pause * 2).min(Duration::from_secs(3)) };
    }
}

/// Côté invité : port local `127.0.0.1:local_port` à donner à Minecraft. Si la connexion à l'hôte tombe
/// (réseau, relais), elle est rétablie automatiquement ; le port local ne change pas.
pub struct GuestTunnel {
    pub local_port: u16,
    shared: Arc<GuestShared>,
    task: JoinHandle<()>,
    supervisor: JoinHandle<()>,
    sem: Arc<Semaphore>,
    counters: Arc<Counters>,
    max: usize,
}

impl GuestTunnel {
    pub async fn connect(endpoint: Endpoint, host: impl Into<EndpointAddr>) -> Result<Self> {
        Self::connect_with_config(endpoint, host, TunnelConfig::default()).await
    }

    pub async fn connect_with_config(
        endpoint: Endpoint,
        host: impl Into<EndpointAddr>,
        cfg: TunnelConfig,
    ) -> Result<Self> {
        let host: EndpointAddr = host.into();
        let conn = dial(&endpoint, &host, cfg.connect_timeout).await?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let local_port = listener.local_addr()?.port();
        let sem = Arc::new(Semaphore::new(cfg.max_connections));
        let counters = Arc::new(Counters::default());
        let (state, _) = tokio::sync::watch::channel(TunnelState::Ok);
        let shared = Arc::new(GuestShared { conn: std::sync::Mutex::new(conn), state });

        // Superviseur : à la chute de la connexion, la rétablit ; sinon le tunnel est perdu.
        let (sh, ep, h) = (shared.clone(), endpoint, host);
        let supervisor = tokio::spawn(async move {
            loop {
                let c = sh.conn();
                c.closed().await;
                if matches!(Reach::from_conn(&c), Some(r) if r != Reach::Offline) {
                    // L'hôte a explicitement refusé / fermé le monde : inutile d'insister.
                    sh.state.send_replace(TunnelState::Lost);
                    return;
                }
                sh.state.send_replace(TunnelState::Reconnecting);
                match redial(&ep, &h, &cfg).await {
                    Some(n) => {
                        *crate::util::lock(&sh.conn) = n;
                        sh.state.send_replace(TunnelState::Ok);
                    }
                    None => {
                        sh.state.send_replace(TunnelState::Lost);
                        return;
                    }
                }
            }
        });

        let (sh, s2, k2) = (shared.clone(), sem.clone(), counters.clone());
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            let mut st = sh.state.subscribe();
            loop {
                tokio::select! {
                    _ = st.wait_for(|s| *s == TunnelState::Lost) => break,
                    acc = listener.accept() => {
                        let Ok((tcp, _)) = acc else { break };
                        let Ok(permit) = s2.clone().try_acquire_owned() else {
                            k2.rejected.fetch_add(1, Ordering::Relaxed);
                            continue; // tcp fermé au drop
                        };
                        k2.total.fetch_add(1, Ordering::Relaxed);
                        let (sh, k) = (sh.clone(), k2.clone());
                        tasks.spawn(async move {
                            let _permit = permit;
                            if let Some((send, recv)) = open_stream(&sh, &cfg).await {
                                relay(tcp, send, recv, cfg, &k).await;
                            }
                        });
                    }
                    Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
                }
            }
        });
        Ok(Self { local_port, shared, task, supervisor, sem, counters, max: cfg.max_connections })
    }

    /// Chemin sélectionné (direct ou relais).
    pub fn path_kind(&self) -> PathKind {
        for p in self.shared.conn().paths().iter() {
            if p.is_selected() {
                return if p.is_relay() { PathKind::Relay } else { PathKind::Direct };
            }
        }
        PathKind::Unknown
    }

    pub fn stats(&self) -> TunnelStats {
        self.counters.snapshot(&self.sem, self.max)
    }

    /// État courant de la liaison.
    pub fn state(&self) -> TunnelState {
        *self.shared.state.borrow()
    }

    /// Suivi des changements d'état (événement `tunnel://state`).
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<TunnelState> {
        self.shared.state.subscribe()
    }

    /// Se résout quand le tunnel est PERDU : l'hôte est parti ou refuse, et la reconnexion a échoué.
    pub async fn closed(&self) {
        let mut st = self.shared.state.subscribe();
        let _ = st.wait_for(|s| *s == TunnelState::Lost).await;
    }

    /// Raison annoncée par l'hôte quand il a fermé la connexion (refus, révocation), si elle est connue.
    pub fn close_reason(&self) -> Option<Reach> {
        Reach::from_conn(&self.shared.conn())
    }

    /// Coupe de force la connexion à l'hôte (tests, bascule réseau simulée) : la reconnexion démarre.
    pub fn force_drop_connection(&self) {
        self.shared.conn().close(0u32.into(), b"test-drop");
    }

    pub async fn stop(mut self) {
        self.shared.conn().close(0u32.into(), b"stop");
        self.supervisor.abort();
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

/// Ouvre un flux vers l'hôte pour une connexion TCP de jeu. Si la liaison est perdue, attend la
/// reconnexion (au plus `reconnect_budget`) puis réessaie UNE fois ; sinon abandonne (le TCP est fermé).
async fn open_stream(
    sh: &GuestShared,
    cfg: &TunnelConfig,
) -> Option<(iroh::endpoint::SendStream, iroh::endpoint::RecvStream)> {
    for attempt in 0..2 {
        let mut st = sh.state.subscribe();
        let ready = timeout(cfg.reconnect_budget + SETTLE, st.wait_for(|s| *s != TunnelState::Reconnecting))
            .await
            .map(|r| r.map(|s| *s));
        if !matches!(ready, Ok(Ok(TunnelState::Ok))) {
            return None;
        }
        let c = sh.conn();
        match timeout(cfg.connect_timeout, c.open_bi()).await {
            Ok(Ok(streams)) => return Some(streams),
            _ if attempt == 0 => {
                // Liaison morte sans que QUIC l'ait encore signalé : on la ferme pour déclencher la reconnexion.
                c.close(0u32.into(), b"dead");
                let _ = timeout(Duration::from_millis(200), c.closed()).await;
                // Laisse le superviseur passer en « reconnexion » avant de relire l'état.
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            _ => return None,
        }
    }
    None
}

impl Drop for GuestTunnel {
    fn drop(&mut self) {
        self.shared.conn().close(0u32.into(), b"stop");
        self.supervisor.abort();
        self.task.abort();
    }
}
