//! Contrôle d'accès : appartenance aux groupes et table des collections publiées.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use iroh_blobs::provider::events::{AbortReason, ProviderMessage};
use iroh_blobs::Hash;

use crate::hearth::model::GroupId;
use crate::presence::PeerKey;
use crate::util::lock;

// ---------------------------------------------------------------------------------------------------------
// Contrôle d'accès
// ---------------------------------------------------------------------------------------------------------

/// Appartenance aux groupes, fournie par l'application (état des groupes en mémoire).
pub trait GroupMembers: Send + Sync + 'static {
    fn is_member(&self, group: &GroupId, key: &PeerKey) -> bool;
}

/// Collections servies : racine → groupes qui la possèdent.
#[derive(Default)]
pub(super) struct Index {
    pub(super) roots: Mutex<HashMap<Hash, BTreeSet<GroupId>>>,
}

impl Index {
    pub(super) fn register(&self, group: GroupId, root: Hash) {
        lock(&self.roots).entry(root).or_default().insert(group);
    }

    pub(super) fn unregister(&self, group: &GroupId, root: &Hash) {
        let mut roots = lock(&self.roots);
        if let Some(set) = roots.get_mut(root) {
            set.remove(group);
            if set.is_empty() {
                roots.remove(root);
            }
        }
    }

    pub(super) fn groups(&self) -> BTreeSet<GroupId> {
        lock(&self.roots).values().flatten().copied().collect()
    }

    pub(super) fn contains(&self, group: &GroupId, root: &Hash) -> bool {
        lock(&self.roots).get(root).is_some_and(|s| s.contains(group))
    }

    /// Les collections servies pour ce groupe.
    pub(super) fn roots_of(&self, group: &GroupId) -> Vec<Hash> {
        lock(&self.roots).iter().filter(|(_, g)| g.contains(group)).map(|(r, _)| *r).collect()
    }
}

/// Tâche qui répond aux événements d'iroh-blobs (connexion, requête) selon la table et l'appartenance.
pub(super) async fn gate_loop(
    mut rx: tokio::sync::mpsc::Receiver<ProviderMessage>,
    index: Arc<Index>,
    members: Arc<dyn GroupMembers>,
) {
    let mut peers: HashMap<u64, PeerKey> = HashMap::new();
    let deny = Err(AbortReason::Permission);
    while let Some(msg) = rx.recv().await {
        match msg {
            ProviderMessage::ClientConnected(m) => {
                let ok = m
                    .inner
                    .endpoint_id
                    .map(|id| *id.as_bytes())
                    .filter(|key| index.groups().iter().any(|g| members.is_member(g, key)));
                let res = match ok {
                    Some(key) => {
                        peers.insert(m.inner.connection_id, key);
                        Ok(())
                    }
                    None => deny,
                };
                m.tx.send(res).await.ok();
            }
            ProviderMessage::ConnectionClosed(m) => {
                peers.remove(&m.inner.connection_id);
            }
            ProviderMessage::GetRequestReceived(m) => {
                let hash = m.inner.request.hash;
                let allowed = peers.get(&m.inner.connection_id).is_some_and(|key| {
                    index.groups().iter().any(|g| index.contains(g, &hash) && members.is_member(g, key))
                });
                m.tx.send(if allowed { Ok(()) } else { deny }).await.ok();
            }
            ProviderMessage::GetManyRequestReceived(m) => {
                m.tx.send(deny).await.ok();
            }
            ProviderMessage::PushRequestReceived(m) => {
                m.tx.send(deny).await.ok();
            }
            ProviderMessage::ObserveRequestReceived(m) => {
                m.tx.send(deny).await.ok();
            }
            ProviderMessage::Throttle(m) => {
                m.tx.send(Ok(())).await.ok();
            }
            _ => {}
        }
    }
}
