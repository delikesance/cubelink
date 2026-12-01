//! Relais entre une connexion TCP locale et un flux QUIC, avec délai d'inactivité.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use iroh::endpoint::Connection;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::{Counters, TunnelConfig};

/// Ferme la connexion QUIC quand la tâche qui la possède est terminée ou abandonnée.
pub(super) struct ConnGuard(pub(super) Connection);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"stop");
    }
}

pub(super) async fn pump<R, W>(r: &mut R, w: &mut W, idle: Duration, counter: &AtomicU64) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = timeout(idle, r.read(&mut buf))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "inactivité"))??;
        if n == 0 {
            return Ok(());
        }
        timeout(idle, w.write_all(&buf[..n]))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "écriture bloquée"))??;
        counter.fetch_add(n as u64, Ordering::Relaxed);
    }
}

/// Relaie TCP <-> flux QUIC avec propagation de la demi-fermeture dans les deux sens.
pub(super) async fn relay(
    tcp: TcpStream,
    mut send: iroh::endpoint::SendStream,
    mut recv: iroh::endpoint::RecvStream,
    cfg: TunnelConfig,
    c: &Counters,
) {
    let _ = tcp.set_nodelay(true);
    let (mut tr, mut tw) = tcp.into_split();
    let res = {
        let up = async {
            pump(&mut tr, &mut send, cfg.idle_timeout, &c.up).await?;
            send.finish().map_err(io::Error::other)
        };
        let down = async {
            pump(&mut recv, &mut tw, cfg.idle_timeout, &c.down).await?;
            let _ = tw.shutdown().await;
            io::Result::Ok(())
        };
        tokio::try_join!(up, down)
    };
    if res.is_err() {
        // L'hôte plein (ou trop de connexions de ce pair) réinitialise le flux avec CLOSE_FULL : on le compte
        // pour que l'interface puisse l'expliquer. La lecture est déjà en erreur : la réponse est immédiate.
        if let Ok(Ok(Some(code))) = timeout(Duration::from_millis(50), recv.received_reset()).await {
            if code.into_inner() == u64::from(crate::reach::CLOSE_FULL) {
                c.full.fetch_add(1, Ordering::Relaxed);
            }
        }
        let _ = send.reset(0u32.into());
        let _ = recv.stop(0u32.into());
    }
}
