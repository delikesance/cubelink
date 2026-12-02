//! Cible réseau : un membre joint par le protocole Hearth.

use std::collections::BTreeSet;
use std::time::Duration;

use futures_util::future::BoxFuture;
use iroh::{Endpoint, EndpointAddr};

use super::{OutboxEntry, PushError, Replica, ReplicaKind, CONFIRM_TIMEOUT, POLL_INTERVAL, REFUSED_PREFIX};
use crate::hearth::model::GroupId;
use crate::hearth::proto::{HearthConn, NetError};

/// Un membre joint par `cubelink/hearth/1` : on lui annonce la version (`OfferVersion`), il rapatrie les blobs de
/// son côté, puis on l'interroge (`HaveVersion`) jusqu'à ce qu'il ait **tout**.
pub struct MemberReplica {
    endpoint: Endpoint,
    addr: EndpointAddr,
    groups: BTreeSet<GroupId>,
    confirm_timeout: Duration,
}

impl MemberReplica {
    /// `groups` : les groupes que ce membre partage avec nous.
    pub fn new(endpoint: Endpoint, addr: EndpointAddr, groups: BTreeSet<GroupId>) -> Self {
        Self { endpoint, addr, groups, confirm_timeout: CONFIRM_TIMEOUT }
    }

    /// Délai accordé au membre pour tout rapatrier (par défaut [`CONFIRM_TIMEOUT`]).
    pub fn with_confirm_timeout(mut self, t: Duration) -> Self {
        self.confirm_timeout = t;
        self
    }
}

impl Replica for MemberReplica {
    fn id(&self) -> String {
        hex::encode(self.addr.id.as_bytes())
    }

    fn kind(&self) -> ReplicaKind {
        ReplicaKind::Member
    }

    fn serves(&self, group: &GroupId) -> bool {
        self.groups.contains(group)
    }

    fn push<'a>(&'a self, entry: &'a OutboxEntry) -> BoxFuture<'a, Result<(), PushError>> {
        Box::pin(async move {
            let conn = HearthConn::connect(&self.endpoint, self.addr.clone())
                .await
                .map_err(|e| PushError::new(e.to_string()))?;
            conn.offer_version(&entry.version).await.map_err(|e| PushError::new(e.to_string()))?;
            let group = entry.group_id();
            let id = entry.id();
            let deadline = tokio::time::Instant::now() + self.confirm_timeout;
            loop {
                match conn.have_version(&group, &id).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    // Le membre ne prendra pas cette version (trop grosse d'un coup) : inutile de l'attendre.
                    Err(NetError::Rejected(r)) if r.starts_with(REFUSED_PREFIX) => {
                        return Err(PushError::refused(r[REFUSED_PREFIX.len()..].trim()));
                    }
                    Err(e) => return Err(PushError::new(e.to_string())),
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(PushError::new("le membre n'a pas fini de récupérer la version"));
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        })
    }
}
