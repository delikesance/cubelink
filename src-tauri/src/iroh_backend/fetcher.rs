//! État de partage de l'hôte et transport d'invité enveloppé (coupure d'essai, reprise, adresse rafraîchie).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use core_lib::types::{Error, Result as CoreResult};
use p2p_lib::transfer::send::{BlobTransport, FetchRequest, Host, IrohTransport};

use super::watchdog::Activity;
use crate::state::lock;

/// Hôte courant (instance partagée) lu par les handlers de p2p à chaque requête ; `None` = rien de partagé.
#[derive(Default)]
pub(super) struct ShareState {
    cur: RwLock<Option<Arc<Host>>>,
}

impl ShareState {
    pub(super) fn current(&self) -> Option<Arc<Host>> {
        self.cur.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub(super) fn set(&self, s: Option<Arc<Host>>) {
        *self.cur.write().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

pub(super) struct Fetcher {
    pub(super) inner: Arc<IrohTransport>,
    /// Test : fait échouer le n-ième `fetch` (1 = premier), une fois, par une coupure réseau.
    pub(super) cut_at: Arc<Mutex<Option<usize>>>,
    pub(super) calls: AtomicUsize,
    /// Dernière activité (octets reçus) : alimente le délai d'inactivité.
    pub(super) activity: Arc<Activity>,
    /// Silence maximal d'un téléchargement avant de le relancer.
    pub(super) stall_retry: Duration,
    /// Re-résout l'adresse de l'hôte (appelé avant chaque reprise après erreur ou silence).
    pub(super) refresh: Arc<dyn Fn() + Send + Sync>,
    /// Vrai après une tentative en échec : la prochaine re-résout l'hôte.
    pub(super) dirty: std::sync::atomic::AtomicBool,
}

impl BlobTransport for Fetcher {
    async fn serve(&self, _host: Arc<Host>) -> CoreResult<()> {
        Ok(())
    }

    async fn fetch(
        &self,
        peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> CoreResult<()> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut c = lock(&self.cut_at);
            if *c == Some(n) {
                *c = None;
                return Err(Error::Network("coupure simulée".into()));
            }
        }
        // Après un échec ou un silence, l'hôte a pu redémarrer : on re-résout son adresse avant de réessayer.
        if self.dirty.swap(false, Ordering::SeqCst) {
            (self.refresh)();
        }
        let (act, local) = (self.activity.clone(), Arc::new(Activity::new()));
        let l2 = local.clone();
        let counted = move |n: u64| {
            act.touch();
            l2.touch();
            on_bytes(n);
        };
        let fut = self.inner.fetch(peer, req, &counted, cancel);
        tokio::pin!(fut);
        let res = loop {
            tokio::select! {
                r = &mut fut => break r,
                _ = tokio::time::sleep(Duration::from_millis(250).min(self.stall_retry)) => {
                    if local.idle() >= self.stall_retry {
                        // Muet : on abandonne ce fichier ; la reprise (backoff p2p) re-résout l'hôte et rouvre
                        // des connexions neuves (celles en cache sont peut-être mortes : hôte redémarré).
                        self.inner.forget_peer(peer);
                        break Err(Error::Network("l'ami ne répond plus".into()));
                    }
                }
            }
        };
        if matches!(res, Err(ref e) if !matches!(e, Error::Cancelled)) {
            self.dirty.store(true, Ordering::SeqCst);
        }
        res
    }
}
