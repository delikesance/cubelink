//! Transport iroh : construction, connexions ouvertes et cycle de vie.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use core_lib::types::Result;
use iroh::endpoint::Connection;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr};
use iroh_blobs::store::fs::options::Options as FsOptions;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::store::{GcConfig, ProtectCb, ProtectOutcome};
use iroh_blobs::BlobsProtocol;

use super::{net, ControlHandler, GatedBlobsHandler, HostProvider, HostsProvider, Protected, GC_INTERVAL};
use crate::transfer::send::{Host, PeerId};
use crate::util::lock;

/// Transport iroh. Un `Endpoint` et un `FsStore` (dossier propre à ce nœud) par instance.
/// L'endpoint doit avoir été créé avec les ALPN `CONTROL_ALPN` et `iroh_blobs::ALPN`
/// uniquement s'il sert ; un nœud purement invité peut n'en déclarer aucun.
pub struct IrohTransport {
    pub(super) endpoint: Endpoint,
    pub(super) store: FsStore,
    pub(super) protected: Arc<Protected>,
    pub(super) peers: Mutex<HashMap<PeerId, EndpointAddr>>,
    pub(super) router: Mutex<Option<Router>>,
    /// Connexions QUIC réutilisées d'un fichier à l'autre, par pair et par ALPN (contrôle, blobs) : une
    /// poignée de main par transfert au lieu de deux par fichier, et UN contrôle de congestion partagé par
    /// tous les fichiers en vol (débit équitable pour l'hôte, pas de rafale de connexions).
    pub(super) conns: Mutex<HashMap<(PeerId, &'static [u8]), Connection>>,
    /// Sérialise l'ouverture des connexions : les fetchs simultanés du début attendent la même connexion.
    pub(super) connecting: tokio::sync::Mutex<()>,
    /// Connexions ouvertes depuis la création (diagnostic, tests).
    pub(super) opened: AtomicU64,
}

impl IrohTransport {
    pub async fn new(endpoint: Endpoint, store_dir: impl AsRef<Path>) -> Result<Self> {
        Self::with_gc(endpoint, store_dir, GC_INTERVAL).await
    }

    /// Comme [`Self::new`], avec la fréquence du ramasse-miettes (tests).
    pub async fn with_gc(
        endpoint: Endpoint,
        store_dir: impl AsRef<Path>,
        gc_interval: std::time::Duration,
    ) -> Result<Self> {
        let protected = Arc::new(Protected::default());
        let p = protected.clone();
        let add_protected: ProtectCb = Arc::new(move |live| {
            let keep = p.snapshot();
            Box::pin(async move {
                live.extend(keep);
                ProtectOutcome::Continue
            })
        });
        let root = store_dir.as_ref();
        let mut opts = FsOptions::new(root);
        opts.gc = Some(GcConfig { interval: gc_interval, add_protected: Some(add_protected) });
        let store = FsStore::load_with_opts(root.join("blobs.db"), opts).await.map_err(net)?;
        // Migration (#90) : les versions précédentes posaient une étiquette persistante « auto-… » sur chaque copie
        // servie, qui la gardait indéfiniment (même après redémarrage). Rien ici ne s'appuie sur une étiquette
        // persistante : on les retire pour que le ramasse-miettes récupère ces copies. Échec sans gravité.
        let _ = store.tags().delete_prefix("auto-").await;
        Ok(Self {
            endpoint,
            store,
            protected,
            peers: Mutex::new(HashMap::new()),
            router: Mutex::new(None),
            conns: Mutex::new(HashMap::new()),
            connecting: tokio::sync::Mutex::new(()),
            opened: AtomicU64::new(0),
        })
    }

    /// Oublie (sans les fermer) les connexions en cache vers `peer` : les prochains fichiers en rouvrent de
    /// neuves, ceux en vol finissent sur les anciennes. Après un silence, la connexion est peut-être morte.
    pub fn forget_peer(&self, peer: &str) {
        lock(&self.conns).retain(|(p, _), _| p != peer);
    }

    /// Nombre de connexions sortantes ouvertes pour des transferts depuis la création.
    pub fn connections_opened(&self) -> u64 {
        self.opened.load(Ordering::Relaxed)
    }

    /// Fin d'un transfert : ferme les connexions réutilisées vers `peer`.
    pub fn close_peer(&self, peer: &str) {
        let mut conns = lock(&self.conns);
        conns.retain(|(p, _), c| {
            if p == peer {
                c.close(0u32.into(), b"done");
            }
            p != peer
        });
    }

    /// Adresse à communiquer aux pairs.
    pub fn addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Identifiant (clé publique) de ce nœud, comme vu par les pairs.
    pub fn id(&self) -> PeerId {
        self.endpoint.id().to_string()
    }

    /// Enregistre comment joindre un pair ; renvoie son `PeerId`.
    pub fn add_peer(&self, addr: EndpointAddr) -> PeerId {
        let id = addr.id.to_string();
        let old = lock(&self.peers).insert(id.clone(), addr.clone());
        // Adresse changée (hôte redémarré, re-résolution après un silence) : les connexions en cache sont
        // peut-être mortes sans le savoir ; les suivantes seront rouvertes vers la nouvelle adresse.
        if old.is_some_and(|o| o != addr) {
            lock(&self.conns).retain(|(p, _), _| *p != id);
        }
        id
    }

    /// Handlers hôte à enregistrer dans un `Router` externe (un seul `Router` pour tous les
    /// protocoles) : `CONTROL_ALPN` -> contrôle, `iroh_blobs::ALPN` -> blobs gardés.
    /// L'endpoint doit déclarer ces deux ALPN. `serve` s'appuie sur cette méthode.
    pub fn handlers(&self, host: Arc<Host>) -> (ControlHandler, GatedBlobsHandler) {
        self.handlers_dynamic(Arc::new(move || Some(host.clone())))
    }

    /// Comme [`Self::handlers`], mais l'hôte est demandé à chaque connexion/requête : `None`
    /// refuse tout (rien de partagé). Permet de changer d'instance partagée à chaud.
    pub fn handlers_dynamic(&self, host: HostProvider) -> (ControlHandler, GatedBlobsHandler) {
        self.handlers_multi(Arc::new(move || host().into_iter().collect()))
    }

    /// Comme [`Self::handlers_dynamic`], avec plusieurs hôtes servis en même temps (partie partagée et modpacks
    /// de groupe) : chaque requête va au premier hôte qui autorise le pair et sert le fichier demandé.
    pub fn handlers_multi(&self, hosts: HostsProvider) -> (ControlHandler, GatedBlobsHandler) {
        *lock(&self.protected.host) = Some(hosts.clone());
        let control =
            ControlHandler { hosts: hosts.clone(), store: self.store.clone(), known: self.protected.known.clone() };
        let blobs = GatedBlobsHandler { hosts, inner: BlobsProtocol::new(&self.store, None) };
        (control, blobs)
    }

    /// Arrête le routeur (hôte).
    pub async fn shutdown(&self) {
        let r = lock(&self.router).take();
        if let Some(r) = r {
            let _ = r.shutdown().await;
        }
    }
}
