//! Tâche N5 : base SQLite des amis et de la file de demandes d'amis.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use core_lib::types::{Error, Friend, FriendRequest, Result, TrustLevel, VerifyCode};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};

/// Version courante du schéma (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 2;

/// Nombre maximal d'adresses IP mémorisées par ami.
pub const MAX_PEER_ADDRS: usize = 8;
const MAX_RELAY_CHARS: usize = 256;

/// Comment joindre un ami : relais d'attache (URL) + indices d'adresses IP directes (`ip:port`).
/// Ce ne sont que des indices : ils peuvent être périmés (la clé publique reste la vérité).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeerAddr {
    pub relay: Option<String>,
    pub addrs: Vec<String>,
}

impl PeerAddr {
    /// Retire les valeurs invalides (adresse illisible, relais trop long), dédoublonne et borne.
    fn sanitized(&self) -> PeerAddr {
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

const BUSY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_NAME_CHARS: usize = 64;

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

fn db(e: rusqlite::Error) -> Error {
    Error::Other(format!("base des amis : {e}"))
}

fn now() -> i64 {
    crate::util::now_secs() as i64
}

fn check_key(key: &str) -> Result<()> {
    let ok = key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("clé publique invalide (64 caractères hexadécimaux minuscules attendus) : {key:?}")))
    }
}

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Invalid("nom vide".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid(format!("nom trop long (max {MAX_NAME_CHARS} caractères)")));
    }
    if name.chars().any(char::is_control) {
        return Err(Error::Invalid("nom : caractères de contrôle interdits".into()));
    }
    Ok(())
}

/// Format `XXXX · XXXX · XXXX · XXXX` (hex majuscules).
fn check_verify_code(code: &str) -> Result<()> {
    let groups: Vec<&str> = code.split(" · ").collect();
    let ok = groups.len() == 4
        && groups.iter().all(|g| g.len() == 4 && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "code de vérification invalide (format « XXXX · XXXX · XXXX · XXXX » attendu) : {code:?}"
        )))
    }
}

fn trust_str(t: &TrustLevel) -> &'static str {
    match t {
        TrustLevel::Ask => "ask",
        TrustLevel::Always => "always",
    }
}

fn parse_trust(s: &str) -> rusqlite::Result<TrustLevel> {
    match s {
        "ask" => Ok(TrustLevel::Ask),
        "always" => Ok(TrustLevel::Always),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            format!("niveau de confiance inconnu : {other}").into(),
        )),
    }
}

fn row_to_friend(r: &Row<'_>) -> rusqlite::Result<Friend> {
    let trust: String = r.get(2)?;
    Ok(Friend { public_key: r.get(0)?, name: r.get(1)?, trust: parse_trust(&trust)?, added_at: r.get(3)? })
}

fn row_to_request(r: &Row<'_>) -> rusqlite::Result<FriendRequest> {
    Ok(FriendRequest {
        public_key: r.get(0)?,
        name: r.get(1)?,
        verify_code: VerifyCode(r.get(2)?),
        received_at: r.get(3)?,
    })
}

/// Relit une adresse stockée ; une ligne corrompue donne une adresse vide (jamais une erreur).
fn decode_addr(relay: Option<String>, addrs_json: &str) -> PeerAddr {
    let addrs: Vec<String> = serde_json::from_str(addrs_json).unwrap_or_default();
    PeerAddr { relay, addrs }.sanitized()
}

/// Échappe `%`, `_` et `\` pour un `LIKE ... ESCAPE '\'`.
fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Migrations incrémentales : l'entrée `i` fait passer le schéma de la version `i` à `i + 1`.
const MIGRATIONS: &[&str] = &[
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

fn migrate(conn: &mut Connection) -> Result<()> {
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

fn insert_friend(conn: &Connection, f: &Friend) -> Result<()> {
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

#[cfg(test)]
mod tests;
