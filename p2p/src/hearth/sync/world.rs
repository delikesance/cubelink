//! Magasin de mondes : ouverture, arrêt, libération et état des collections.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::format::collection::Collection;
use iroh_blobs::provider::events::{ConnectMode, EventMask, EventSender, ObserveMode, RequestMode, ThrottleMode};
use iroh_blobs::store::fs::options::Options as FsOptions;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::store::GcConfig;
use iroh_blobs::{BlobFormat, BlobsProtocol, Hash, HashAndFormat};

use super::{
    gate_loop, io_err, parse_tag, store_err, tag_name, GroupMembers, Index, Inner, SyncError, WorldStore, GC_INTERVAL,
    TAG_PREFIX,
};
use crate::hearth::model::GroupId;
use crate::hearth::version::BlobHash;

impl WorldStore {
    /// Ouvre (ou crée) le magasin dans `dir` (par exemple `<données>/hearth/blobs`). Doit être appelé depuis un
    /// runtime tokio : la tâche de contrôle d'accès y est lancée.
    pub async fn open(dir: impl AsRef<Path>, members: Arc<dyn GroupMembers>) -> Result<Self, SyncError> {
        let root = dir.as_ref();
        std::fs::create_dir_all(root).map_err(io_err(format!("création de {}", root.display())))?;
        let mut opts = FsOptions::new(root);
        // Ramasse-miettes : seules les données sans étiquette ni étiquette temporaire (imports et rapatriements
        // abandonnés) sont supprimées.
        opts.gc = Some(GcConfig { interval: GC_INTERVAL, add_protected: None });
        let store = FsStore::load_with_opts(root.join("blobs.db"), opts).await.map_err(store_err)?;

        let index = Arc::new(Index::default());
        let mut tags = store.tags().list_prefix(TAG_PREFIX).await.map_err(store_err)?;
        while let Some(t) = tags.next().await {
            let t = t.map_err(store_err)?;
            if let (Some((group, hash)), BlobFormat::HashSeq) = (parse_tag(&t.name.0), t.format) {
                if hash == t.hash {
                    index.register(group, hash);
                }
            }
        }
        drop(tags);

        // Connexion, requête `Get` : interceptées. `GetMany`, `Push` : désactivées. `Observe` : interceptée (refusée).
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::Intercept,
            get_many: RequestMode::Disabled,
            push: RequestMode::Disabled,
            observe: ObserveMode::Intercept,
            throttle: ThrottleMode::None,
        };
        let (events, rx) = EventSender::channel(64, mask);
        let gate = tokio::spawn(gate_loop(rx, index.clone(), members));
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                index,
                stamps: Mutex::new(HashMap::new()),
                gate: Mutex::new(Some(gate)),
                events,
            }),
        })
    }

    /// Handler iroh-blobs à enregistrer dans le `Router` sous [`HEARTH_BLOBS_ALPN`] (jamais sous
    /// `iroh_blobs::ALPN`, réservé au transfert des mondes solo). L'endpoint doit déclarer cet ALPN.
    pub fn blobs_handler(&self) -> BlobsProtocol {
        BlobsProtocol::new(&self.inner.store, Some(self.inner.events.clone()))
    }

    pub(super) fn store(&self) -> &iroh_blobs::api::Store {
        &self.inner.store
    }

    /// Arrête le magasin (à appeler avant de supprimer son dossier).
    pub async fn shutdown(&self) -> Result<(), SyncError> {
        self.store().shutdown().await.map_err(store_err)
    }

    // --- publication -----------------------------------------------------------------------------------

    /// Cesse de protéger et de servir une collection (version écartée par le ramasse-miettes des versions). Les
    /// blobs qu'aucune autre collection n'utilise sont supprimés au prochain passage du ramasse-miettes.
    pub async fn release(&self, group: &GroupId, collection: &BlobHash) -> Result<(), SyncError> {
        let root = Hash::from_bytes(*collection);
        self.inner.index.unregister(group, &root);
        self.store().tags().delete(tag_name(group, &root)).await.map_err(store_err)?;
        Ok(())
    }

    /// Octets que les mondes de ce groupe occupent dans le magasin : les blobs des collections qu'il garde, chacun
    /// compté une fois même s'il sert à plusieurs versions (un fichier inchangé d'une version à l'autre n'est qu'un blob).
    /// Un blob partagé avec un autre groupe compte pour chacun : c'est la part que ce groupe référence, pas l'espace
    /// qu'on récupérerait en l'oubliant. Les parties absentes ou incomplètes ne comptent pas.
    pub async fn group_bytes(&self, group: &GroupId) -> u64 {
        let mut seen: HashSet<Hash> = HashSet::new();
        let mut total = 0u64;
        for root in self.inner.index.roots_of(group) {
            if seen.insert(root) {
                if let Ok(BlobStatus::Complete { size }) = self.store().blobs().status(root).await {
                    total += size;
                }
            }
            let Ok(coll) = Collection::load(root, self.store()).await else { continue };
            for (_, hash) in coll.iter() {
                if seen.insert(*hash) {
                    if let Ok(BlobStatus::Complete { size }) = self.store().blobs().status(*hash).await {
                        total += size;
                    }
                }
            }
        }
        total
    }

    /// Cette collection est-elle présente en entier (liste, noms et fichiers) ?
    pub async fn is_complete(&self, collection: &BlobHash) -> bool {
        let root = Hash::from_bytes(*collection);
        match self.store().remote().local(HashAndFormat::hash_seq(root)).await {
            Ok(info) => info.is_complete(),
            Err(_) => false,
        }
    }

    /// Étiquette et sert une collection déjà complète pour `group` (cas d'une version qu'un autre groupe ou une
    /// restauration réutilise).
    pub async fn adopt(&self, group: &GroupId, collection: &BlobHash) -> Result<(), SyncError> {
        if !self.is_complete(collection).await {
            return Err(SyncError::Invalid("collection incomplète".into()));
        }
        let root = Hash::from_bytes(*collection);
        self.store().tags().set(tag_name(group, &root), HashAndFormat::hash_seq(root)).await.map_err(store_err)?;
        self.inner.index.register(*group, root);
        Ok(())
    }
}
