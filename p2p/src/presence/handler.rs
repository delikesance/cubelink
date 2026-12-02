//! Côté serveur : répond aux amis acceptés, ferme la connexion des autres sans un octet.

use std::sync::Arc;

use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};

use super::addr::{notify, observed_addr, SharedSink};
use super::{FriendLookup, InGameSlot, PeerKey, FLAG_IN_GAME, PING, PONG, SERVER_IO_TIMEOUT};

/// Côté serveur : répond `PONG` aux seuls amis acceptés.
#[derive(Clone)]
pub struct PresenceHandler {
    pub(super) friends: Arc<dyn FriendLookup>,
    pub(super) sink: SharedSink,
    pub(super) in_game: InGameSlot,
}

impl std::fmt::Debug for PresenceHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PresenceHandler")
    }
}

impl ProtocolHandler for PresenceHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let key: PeerKey = *conn.remote_id().as_bytes();
        if !self.friends.is_friend(&key) {
            conn.close(1u32.into(), b"");
            return Ok(());
        }
        // Un ami nous joint : son adresse du moment est la meilleure qu'on ait.
        notify(&self.sink, observed_addr(&conn));
        let served = async {
            let (mut send, mut recv) = conn.accept_bi().await.ok()?;
            let mut buf = [0u8; 4];
            recv.read_exact(&mut buf).await.ok()?;
            if &buf != PING {
                return None;
            }
            let in_game = crate::util::lock(&self.in_game).as_ref().is_some_and(|f| f());
            send.write_all(PONG).await.ok()?;
            send.write_all(&[if in_game { FLAG_IN_GAME } else { 0 }]).await.ok()?;
            send.finish().ok()?;
            // Laisse au client le temps de lire la réponse avant de fermer.
            let _ = tokio::time::timeout(SERVER_IO_TIMEOUT, conn.closed()).await;
            Some(())
        };
        if tokio::time::timeout(SERVER_IO_TIMEOUT * 2, served).await.is_err() {
            conn.close(2u32.into(), b"");
        }
        Ok(())
    }
}
