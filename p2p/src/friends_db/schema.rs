//! Schéma SQLite : migrations successives.

use core_lib::types::{Error, Result};
use rusqlite::Connection;

use super::convert::db;
use super::SCHEMA_VERSION;

/// Migrations incrémentales : l'entrée `i` fait passer le schéma de la version `i` à `i + 1`.
pub(super) const MIGRATIONS: &[&str] = &[
    // v0 -> v1
    "CREATE TABLE friends (
        public_key TEXT PRIMARY KEY NOT NULL,
        name       TEXT NOT NULL,
        trust      TEXT NOT NULL CHECK (trust IN ('ask','always')),
        added_at   INTEGER NOT NULL
     );
     CREATE TABLE requests (
        public_key  TEXT PRIMARY KEY NOT NULL,
        name        TEXT NOT NULL,
        verify_code TEXT NOT NULL,
        received_at INTEGER NOT NULL,
        direction   TEXT NOT NULL CHECK (direction IN ('in','out'))
     );
     CREATE INDEX idx_requests_received ON requests(received_at DESC);",
    // v1 -> v2 : adresses de contact des pairs (additif : aucune table existante n'est modifiée).
    // Pas de clé étrangère : l'adresse d'une demande sortante est connue avant que l'ami n'existe.
    "CREATE TABLE friend_addrs (
        public_key TEXT PRIMARY KEY NOT NULL,
        relay      TEXT,
        addrs      TEXT NOT NULL DEFAULT '[]',
        updated_at INTEGER NOT NULL
     );",
];

pub(super) fn migrate(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db)?;
    if current > SCHEMA_VERSION {
        return Err(Error::Other(format!(
            "base des amis trop récente (version {current}, supportée {SCHEMA_VERSION})"
        )));
    }
    for v in current..SCHEMA_VERSION {
        let tx = conn.transaction().map_err(db)?;
        tx.execute_batch(MIGRATIONS[v as usize]).map_err(db)?;
        tx.pragma_update(None, "user_version", v + 1).map_err(db)?;
        tx.commit().map_err(db)?;
    }
    Ok(())
}
