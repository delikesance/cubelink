//! Tâche N5 : base SQLite des amis et de la file de demandes d'amis.

mod addr;
mod convert;
mod friends;
mod requests;
mod schema;
#[cfg(test)]
mod tests;

pub use addr::{PeerAddr, MAX_PEER_ADDRS};
pub use requests::Direction;

use convert::db;
use schema::migrate;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use core_lib::types::{Error, Result};
use rusqlite::{params, Connection};

/// Version courante du schéma (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 2;

const BUSY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_NAME_CHARS: usize = 64;

/// Base SQLite des amis et des demandes d'amis.
pub struct FriendsDb {
    conn: Mutex<Connection>,
}

impl FriendsDb {
    /// Ouvre (et crée / migre) la base. Mode WAL.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path.as_ref()).map_err(db)?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(db)?;
        conn.pragma_update(None, "journal_mode", "WAL").map_err(db)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(db)?;
        Self::init(conn)
    }

    /// Base en mémoire (tests, mode éphémère).
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db)?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON").map_err(db)?;
        migrate(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Ferme la connexion au fichier : le fichier (et son journal WAL) est libéré, sans attendre que tous les `Arc`
    /// de la base disparaissent. Sous Windows, SQLite ouvre le fichier sans partage de renommage : tant qu'une
    /// connexion vit, `friends.db` ne peut ni être renommé ni remplacé (restauration d'identité).
    ///
    /// La base reste utilisable en apparence mais vide et sans schéma : tout appel ultérieur renvoie une erreur
    /// (jamais de lecture ou d'écriture sur le fichier). À réserver à l'arrêt de l'application.
    pub fn close(&self) {
        if let Ok(mem) = Connection::open_in_memory() {
            // L'ancienne connexion est détruite ici (dernière connexion : SQLite fait le checkpoint du WAL).
            drop(std::mem::replace(&mut *self.lock(), mem));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        crate::util::lock(&self.conn)
    }

    /// Version de schéma de la base.
    pub fn schema_version(&self) -> Result<i64> {
        self.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db)
    }

    /// Copie cohérente de la base (amis, demandes, adresses) pour la sauvegarde d'identité.
    ///
    /// `VACUUM INTO` : jamais de copie brute du fichier, la base tourne en WAL et une partie des données peut ne pas
    /// être encore dans le fichier principal. `scratch` est un dossier privé où le fichier temporaire vit le temps
    /// de la lecture (il est supprimé dans tous les cas).
    pub fn snapshot_bytes(&self, scratch: &Path) -> Result<Vec<u8>> {
        std::fs::create_dir_all(scratch).map_err(|e| Error::Other(format!("dossier temporaire : {e}")))?;
        let mut nonce = [0u8; 8];
        rand::Rng::fill_bytes(&mut rand::rand_core::UnwrapErr(rand::rngs::SysRng), &mut nonce);
        let tmp = scratch.join(format!("snapshot-{}.tmp", hex::encode(nonce)));
        let res = (|| -> Result<Vec<u8>> {
            // Fichier vide créé d'abord, en 0600 sous unix (VACUUM INTO accepte un fichier vide) : la copie contient
            // les clés et adresses des amis, elle ne doit pas être lisible par les autres comptes.
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(&tmp).map_err(|e| Error::Other(format!("fichier temporaire : {e}")))?;
            self.lock().execute("VACUUM INTO ?1", params![tmp.to_string_lossy()]).map_err(db)?;
            std::fs::read(&tmp).map_err(|e| Error::Other(format!("lecture de la copie des amis : {e}")))
        })();
        let _ = std::fs::remove_file(&tmp);
        res
    }

    // ----- amis -----
}
