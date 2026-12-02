//! Opérations sur les amis : ajout, lecture, suppression, confiance et renommage.

use core_lib::types::{Error, Friend, Result, TrustLevel};
use rusqlite::{params, Connection, OptionalExtension};

use super::convert::{check_key, check_name, db, row_to_friend, trust_str};
use super::FriendsDb;

impl FriendsDb {
    /// Ajoute un ami. `Error::Invalid` si la clé est déjà présente ou si une entrée est invalide.
    pub fn add_friend(&self, friend: &Friend) -> Result<()> {
        check_key(&friend.public_key)?;
        check_name(&friend.name)?;
        insert_friend(&self.lock(), friend)
    }

    pub fn get_friend(&self, public_key: &str) -> Result<Option<Friend>> {
        check_key(public_key)?;
        self.lock()
            .query_row(
                "SELECT public_key, name, trust, added_at FROM friends WHERE public_key = ?1",
                params![public_key],
                row_to_friend,
            )
            .optional()
            .map_err(db)
    }

    pub fn is_friend(&self, public_key: &str) -> Result<bool> {
        check_key(public_key)?;
        self.lock()
            .query_row("SELECT 1 FROM friends WHERE public_key = ?1", params![public_key], |_| Ok(()))
            .optional()
            .map(|o| o.is_some())
            .map_err(db)
    }

    /// Tous les amis, triés par nom (insensible à la casse) puis par clé.
    pub fn list_friends(&self) -> Result<Vec<Friend>> {
        let conn = self.lock();
        let mut st = conn
            .prepare(
                "SELECT public_key, name, trust, added_at FROM friends
                 ORDER BY name COLLATE NOCASE, public_key",
            )
            .map_err(db)?;
        let rows = st.query_map([], row_to_friend).map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Supprime un ami ; renvoie `true` s'il existait.
    pub fn remove_friend(&self, public_key: &str) -> Result<bool> {
        check_key(public_key)?;
        let conn = self.lock();
        let n = conn.execute("DELETE FROM friends WHERE public_key = ?1", params![public_key]).map_err(db)?;
        conn.execute("DELETE FROM friend_addrs WHERE public_key = ?1", params![public_key]).map_err(db)?;
        Ok(n > 0)
    }

    // ----- adresses de contact -----

    /// Change le niveau de confiance. `NotFound` si l'ami est absent.
    pub fn set_trust(&self, public_key: &str, trust: TrustLevel) -> Result<()> {
        check_key(public_key)?;
        let n = self
            .lock()
            .execute("UPDATE friends SET trust = ?2 WHERE public_key = ?1", params![public_key, trust_str(&trust)])
            .map_err(db)?;
        if n == 0 {
            return Err(Error::NotFound(format!("ami {public_key}")));
        }
        Ok(())
    }

    /// Renomme un ami. `NotFound` si absent.
    pub fn rename(&self, public_key: &str, name: &str) -> Result<()> {
        check_key(public_key)?;
        check_name(name)?;
        let n = self
            .lock()
            .execute("UPDATE friends SET name = ?2 WHERE public_key = ?1", params![public_key, name])
            .map_err(db)?;
        if n == 0 {
            return Err(Error::NotFound(format!("ami {public_key}")));
        }
        Ok(())
    }

    // ----- demandes -----
}

pub(super) fn insert_friend(conn: &Connection, f: &Friend) -> Result<()> {
    match conn.execute(
        "INSERT INTO friends (public_key, name, trust, added_at) VALUES (?1, ?2, ?3, ?4)",
        params![f.public_key, f.name, trust_str(&f.trust), f.added_at],
    ) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => {
            Err(Error::Invalid(format!("cet ami existe déjà : {}", f.public_key)))
        }
        Err(e) => Err(db(e)),
    }
}
