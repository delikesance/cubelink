//! Adresses de contact mémorisées pour chaque ami (indices, jamais la vérité).

use core_lib::types::{Error, Result};
use rusqlite::{params, OptionalExtension};

use super::convert::{check_key, db, now};
use super::FriendsDb;

/// Nombre maximal d'adresses IP mémorisées par ami.
pub const MAX_PEER_ADDRS: usize = 8;
pub(super) const MAX_RELAY_CHARS: usize = 256;

/// Comment joindre un ami : relais d'attache (URL) + indices d'adresses IP directes (`ip:port`).
/// Ce ne sont que des indices : ils peuvent être périmés (la clé publique reste la vérité).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeerAddr {
    pub relay: Option<String>,
    pub addrs: Vec<String>,
}

impl PeerAddr {
    /// Retire les valeurs invalides (adresse illisible, relais trop long), dédoublonne et borne.
    pub(super) fn sanitized(&self) -> PeerAddr {
        let relay =
            self.relay.as_deref().map(str::trim).filter(|r| !r.is_empty() && r.chars().count() <= MAX_RELAY_CHARS);
        let mut addrs: Vec<String> = Vec::new();
        for a in &self.addrs {
            if a.parse::<std::net::SocketAddr>().is_ok() && !addrs.contains(a) && addrs.len() < MAX_PEER_ADDRS {
                addrs.push(a.clone());
            }
        }
        PeerAddr { relay: relay.map(str::to_owned), addrs }
    }

    pub fn is_empty(&self) -> bool {
        self.relay.is_none() && self.addrs.is_empty()
    }
}

/// Relit une adresse stockée ; une ligne corrompue donne une adresse vide (jamais une erreur).
pub(super) fn decode_addr(relay: Option<String>, addrs_json: &str) -> PeerAddr {
    let addrs: Vec<String> = serde_json::from_str(addrs_json).unwrap_or_default();
    PeerAddr { relay, addrs }.sanitized()
}

impl FriendsDb {
    /// Mémorise (remplace) l'adresse de contact d'un pair. Renvoie `true` si la valeur stockée a changé.
    /// Une adresse vide n'écrase rien.
    pub fn set_friend_addr(&self, public_key: &str, addr: &PeerAddr) -> Result<bool> {
        check_key(public_key)?;
        let addr = addr.sanitized();
        if addr.is_empty() {
            return Ok(false);
        }
        let json = serde_json::to_string(&addr.addrs).map_err(|e| Error::Other(e.to_string()))?;
        let conn = self.lock();
        let before: Option<(Option<String>, String)> = conn
            .query_row("SELECT relay, addrs FROM friend_addrs WHERE public_key = ?1", params![public_key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(db)?;
        if before.as_ref().is_some_and(|(r, a)| *r == addr.relay && *a == json) {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO friend_addrs (public_key, relay, addrs, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(public_key) DO UPDATE SET relay = excluded.relay, addrs = excluded.addrs,
                updated_at = excluded.updated_at",
            params![public_key, addr.relay, json, now()],
        )
        .map_err(db)?;
        Ok(true)
    }

    pub fn get_friend_addr(&self, public_key: &str) -> Result<Option<PeerAddr>> {
        check_key(public_key)?;
        let row: Option<(Option<String>, String)> = self
            .lock()
            .query_row("SELECT relay, addrs FROM friend_addrs WHERE public_key = ?1", params![public_key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(db)?;
        Ok(row.map(|(relay, addrs)| decode_addr(relay, &addrs)))
    }

    /// Toutes les adresses mémorisées (amis et demandes en cours), clés triées.
    pub fn list_friend_addrs(&self) -> Result<Vec<(String, PeerAddr)>> {
        let conn = self.lock();
        let mut st =
            conn.prepare("SELECT public_key, relay, addrs FROM friend_addrs ORDER BY public_key").map_err(db)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?)))
            .map_err(db)?;
        let all = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?;
        Ok(all.into_iter().map(|(k, relay, addrs)| (k, decode_addr(relay, &addrs))).collect())
    }

    /// Supprime les adresses qui ne correspondent ni à un ami ni à une demande ; renvoie leur nombre.
    pub fn prune_friend_addrs(&self) -> Result<usize> {
        self.lock()
            .execute(
                "DELETE FROM friend_addrs WHERE public_key NOT IN (SELECT public_key FROM friends)
                 AND public_key NOT IN (SELECT public_key FROM requests)",
                [],
            )
            .map_err(db)
    }
}
