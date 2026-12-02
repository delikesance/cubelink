//! Côté serveur : le gestionnaire de connexions Hearth.

use std::sync::Arc;

use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::Endpoint;
use tokio::sync::Semaphore;
use tokio::time::timeout;

use crate::hearth::model::{GroupId, GroupState};
use crate::presence::{observed_addr, PeerKey};

use super::{
    HearthDelegate, Request, Response, CLOSE_BUSY, CLOSE_DENIED, INVITE_TIMEOUT, IO_TIMEOUT, MAX_CONNECTIONS,
    MAX_MESSAGE_BYTES, MAX_REASON_CHARS, MAX_REQUESTS_PER_CONN,
};

/// Côté serveur : à enregistrer dans le `Router` sous [`HEARTH_ALPN`].
#[derive(Clone)]
pub struct HearthHandler {
    pub(super) inner: Arc<HandlerInner>,
}

pub(super) struct HandlerInner {
    pub(super) endpoint: Endpoint,
    pub(super) delegate: Arc<dyn HearthDelegate>,
    pub(super) permits: Semaphore,
}

impl std::fmt::Debug for HearthHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HearthHandler")
    }
}

/// Issue du traitement d'une requête.
#[allow(clippy::large_enum_variant)] // un `Status` porte un bail signé ; la valeur ne vit que le temps d'une réponse
pub(super) enum Served {
    Reply(Response),
    /// Non membre : fermeture sans réponse.
    Deny,
}

pub(super) fn rejected(reason: impl std::fmt::Display) -> Served {
    let mut r: String = reason.to_string().chars().filter(|c| !c.is_control()).take(MAX_REASON_CHARS).collect();
    if r.is_empty() {
        r = "demande refusée".into();
    }
    Served::Reply(Response::Rejected { reason: r })
}

impl HearthHandler {
    pub fn new(endpoint: Endpoint, delegate: Arc<dyn HearthDelegate>) -> Self {
        Self { inner: Arc::new(HandlerInner { endpoint, delegate, permits: Semaphore::new(MAX_CONNECTIONS) }) }
    }

    /// État du groupe si `key` en est membre.
    pub(super) fn member_state(&self, group: &GroupId, key: &PeerKey) -> Option<GroupState> {
        self.inner.delegate.group_state(group).filter(|s| s.is_member(key))
    }

    /// Sert une connexion : plusieurs requêtes, une par flux.
    async fn serve(&self, conn: Connection) {
        let from: PeerKey = *conn.remote_id().as_bytes();
        let addr = observed_addr(&conn);
        for _ in 0..MAX_REQUESTS_PER_CONN {
            let Ok(Ok((mut send, mut recv))) = timeout(IO_TIMEOUT, conn.accept_bi()).await else { return };
            let Ok(Ok(bytes)) = timeout(IO_TIMEOUT, recv.read_to_end(MAX_MESSAGE_BYTES)).await else {
                conn.close(CLOSE_DENIED.into(), b"");
                return;
            };
            let Ok(req) = serde_json::from_slice::<Request>(&bytes) else {
                // Message illisible : un membre honnête n'en envoie pas.
                conn.close(CLOSE_DENIED.into(), b"");
                return;
            };
            let limit = if matches!(req, Request::GroupInvite { .. }) { INVITE_TIMEOUT } else { IO_TIMEOUT };
            let served = match timeout(limit, self.handle(from, &addr, req)).await {
                Ok(s) => s,
                Err(_) => rejected("délai dépassé"),
            };
            let Served::Reply(resp) = served else {
                conn.close(CLOSE_DENIED.into(), b"");
                return;
            };
            let mut body = serde_json::to_vec(&resp).unwrap_or_default();
            if body.is_empty() || body.len() > MAX_MESSAGE_BYTES {
                body = serde_json::to_vec(&Response::Rejected { reason: "réponse trop grosse".into() })
                    .unwrap_or_default();
            }
            let wrote = async {
                send.write_all(&body).await.ok()?;
                send.finish().ok()
            };
            if timeout(IO_TIMEOUT, wrote).await.ok().flatten().is_none() {
                return;
            }
        }
    }
}

impl ProtocolHandler for HearthHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let Ok(_permit) = self.inner.permits.try_acquire() else {
            conn.close(CLOSE_BUSY.into(), b"");
            return Ok(());
        };
        self.serve(conn.clone()).await;
        // Laisse au client le temps de lire la dernière réponse avant de fermer.
        let _ = timeout(IO_TIMEOUT, conn.closed()).await;
        Ok(())
    }
}
