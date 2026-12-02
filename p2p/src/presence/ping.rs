//! Sonde d'un ami : ping direct et lecture de son état.

use iroh::{Endpoint, EndpointAddr, EndpointId};

use super::addr::{notify, observed_addr, SharedSink};
use super::{PeerKey, FLAG_IN_GAME, PING, PONG, PRESENCE_ALPN};
use crate::reach::Reach;

/// Sonde réelle : connexion iroh, `PING`, attente de `PONG`.
pub(super) async fn iroh_ping(
    endpoint: &Endpoint,
    key: PeerKey,
    hint: Option<EndpointAddr>,
    slot: &SharedSink,
) -> Option<bool> {
    match ping_status(endpoint, key, hint).await {
        Ok((addr, in_game)) => {
            notify(slot, addr);
            Some(in_game)
        }
        Err(_) => None,
    }
}

/// Sonde un ami et dit POURQUOI il ne répond pas : `Offline` (injoignable) ou `NotFriend` (il nous a refusé).
/// En cas de succès, renvoie l'adresse observée de l'ami (à mémoriser). Sans délai propre : l'appelant borne.
pub async fn ping_reach(endpoint: &Endpoint, key: PeerKey, hint: Option<EndpointAddr>) -> Result<EndpointAddr, Reach> {
    ping_status(endpoint, key, hint).await.map(|(addr, _)| addr)
}

/// Comme [`ping_reach`], avec en plus « un jeu tourne chez l'ami » (faux pour une ancienne version, qui n'envoie pas l'octet).
pub async fn ping_status(
    endpoint: &Endpoint,
    key: PeerKey,
    hint: Option<EndpointAddr>,
) -> Result<(EndpointAddr, bool), Reach> {
    let addr = match hint {
        Some(a) => a,
        None => match EndpointId::from_bytes(&key) {
            Ok(id) => id.into(),
            Err(_) => return Err(Reach::Offline),
        },
    };
    let Ok(conn) = endpoint.connect(addr, PRESENCE_ALPN).await else { return Err(Reach::Offline) };
    let reply = async {
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        send.write_all(PING).await.ok()?;
        send.finish().ok()?;
        let mut buf = [0u8; 5];
        recv.read_exact(&mut buf).await.ok()?;
        if &buf != PONG {
            return None;
        }
        // Octet d'indicateurs : absent chez une ancienne version (le flux se termine), lu alors comme « pas en jeu ».
        let mut flags = [0u8; 1];
        let in_game = recv.read_exact(&mut flags).await.is_ok() && flags[0] & FLAG_IN_GAME != 0;
        Some(in_game)
    }
    .await;
    let ok = reply.is_some();
    let observed = observed_addr(&conn);
    let reason = if ok { None } else { Reach::from_conn_settled(&conn).await };
    conn.close(0u32.into(), b"");
    if let Some(in_game) = reply {
        Ok((observed, in_game))
    } else {
        Err(reason.unwrap_or(Reach::Offline))
    }
}
