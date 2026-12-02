//! File des demandes d'amis, entrantes et sortantes, et leur acceptation.

use core_lib::types::{Error, Friend, FriendRequest, Result, TrustLevel};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::convert::{check_key, check_name, check_verify_code, db, like_escape, now, row_to_request};
use super::friends::insert_friend;
use super::FriendsDb;

/// Sens d'une demande : reçue (`in`) ou envoyée (`out`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Direction::In => "in",
            Direction::Out => "out",
        }
    }
}

impl FriendsDb {
    /// Insère ou remplace (par clé publique) une demande.
    pub fn upsert_request(&self, req: &FriendRequest, direction: Direction) -> Result<()> {
        check_key(&req.public_key)?;
        check_name(&req.name)?;
        check_verify_code(&req.verify_code.0)?;
        self.lock()
            .execute(
                "INSERT INTO requests (public_key, name, verify_code, received_at, direction)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(public_key) DO UPDATE SET
                    name = excluded.name, verify_code = excluded.verify_code,
                    received_at = excluded.received_at, direction = excluded.direction",
                params![req.public_key, req.name, req.verify_code.0, req.received_at, direction.as_str()],
            )
            .map_err(db)?;
        Ok(())
    }

    pub fn request_count(&self) -> Result<usize> {
        let n: i64 = self.lock().query_row("SELECT COUNT(*) FROM requests", [], |r| r.get(0)).map_err(db)?;
        Ok(n.max(0) as usize)
    }

    /// Page de demandes, de la plus récente à la plus ancienne. `query` : sous-chaîne du nom,
    /// insensible à la casse (ASCII), `%` et `_` traités littéralement.
    pub fn list_requests(&self, offset: usize, limit: usize, query: Option<&str>) -> Result<Vec<FriendRequest>> {
        let offset = i64::try_from(offset).map_err(|_| Error::Invalid("offset trop grand".into()))?;
        let limit = i64::try_from(limit).map_err(|_| Error::Invalid("limite trop grande".into()))?;
        let pattern = query.map(str::trim).filter(|q| !q.is_empty()).map(|q| format!("%{}%", like_escape(q)));
        let conn = self.lock();
        let mut st = conn
            .prepare(
                "SELECT public_key, name, verify_code, received_at FROM requests
                 WHERE (?1 IS NULL OR name LIKE ?1 ESCAPE '\\')
                 ORDER BY received_at DESC, public_key
                 LIMIT ?2 OFFSET ?3",
            )
            .map_err(db)?;
        let rows = st.query_map(params![pattern, limit, offset], row_to_request).map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Supprime une demande ; renvoie `true` si elle existait.
    pub fn remove_request(&self, public_key: &str) -> Result<bool> {
        check_key(public_key)?;
        let n = self.lock().execute("DELETE FROM requests WHERE public_key = ?1", params![public_key]).map_err(db)?;
        Ok(n > 0)
    }

    /// Supprime les demandes reçues (`In`) ; renvoie leur nombre. Au démarrage : décider d'une demande
    /// exige le flux de l'ami, qui n'existe plus après un arrêt, donc ces lignes ne sont plus décidables.
    pub fn remove_incoming_requests(&self) -> Result<usize> {
        self.lock().execute("DELETE FROM requests WHERE direction = ?1", params![Direction::In.as_str()]).map_err(db)
    }

    /// Supprime toutes les demandes (« tout refuser ») ; renvoie leur nombre.
    pub fn remove_all_requests(&self) -> Result<usize> {
        self.lock().execute("DELETE FROM requests", []).map_err(db)
    }

    /// Accepte une demande, atomiquement : la demande est supprimée et l'ami créé (confiance
    /// `Ask`). `NotFound` si la demande est absente, `Invalid` si la clé est déjà ami
    /// (dans ce cas rien n'est modifié).
    pub fn accept_request(&self, public_key: &str) -> Result<Friend> {
        check_key(public_key)?;
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        let name: Option<String> = tx
            .query_row("SELECT name FROM requests WHERE public_key = ?1", params![public_key], |r| r.get(0))
            .optional()
            .map_err(db)?;
        let name = name.ok_or_else(|| Error::NotFound(format!("demande {public_key}")))?;
        tx.execute("DELETE FROM requests WHERE public_key = ?1", params![public_key]).map_err(db)?;
        let friend = Friend { public_key: public_key.to_string(), name, trust: TrustLevel::Ask, added_at: now() };
        insert_friend(&tx, &friend)?;
        tx.commit().map_err(db)?;
        Ok(friend)
    }
}
