//! Tâche S2 : index SQLite du magasin adressé par contenu (SHA-256 -> chemin, taille, références).

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};

use crate::types::{Error, Result};

/// Version courante du schéma (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 2;

const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// Une entrée de l'index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub sha256: String,
    /// Chemin relatif dans le magasin, avec `/`.
    pub rel_path: String,
    pub size: u64,
    /// Compteur de références (jamais négatif).
    pub refs: u32,
    /// Secondes Unix.
    pub created_at: i64,
    pub last_used: i64,
}

fn db(e: rusqlite::Error) -> Error {
    Error::Other(format!("index du magasin : {e}"))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn check_hash(sha256: &str) -> Result<()> {
    let ok = sha256.len() == 64 && sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("hash SHA-256 invalide : {sha256:?}")))
    }
}

/// Chemin relatif d'un objet dans le magasin : `ab/cd/abcdef…`.
pub fn object_rel_path(sha256: &str) -> Result<String> {
    check_hash(sha256)?;
    Ok(format!("{}/{}/{}", &sha256[0..2], &sha256[2..4], sha256))
}

const COLS: &str = "sha256, rel_path, size, refs, created_at, last_used";

fn row_to_entry(r: &Row<'_>) -> rusqlite::Result<Entry> {
    let size: i64 = r.get(2)?;
    let refs: i64 = r.get(3)?;
    Ok(Entry {
        sha256: r.get(0)?,
        rel_path: r.get(1)?,
        size: size.max(0) as u64,
        refs: refs.max(0) as u32,
        created_at: r.get(4)?,
        last_used: r.get(5)?,
    })
}

/// Index du magasin. Une instance = une connexion ; on peut en ouvrir plusieurs sur le même fichier.
pub struct StoreIndex {
    conn: Mutex<Connection>,
}

impl StoreIndex {
    /// Ouvre (et crée / migre) l'index. Mode WAL, `busy_timeout` de 30 s.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut conn = Connection::open(path.as_ref()).map_err(db)?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(db)?;
        // Le passage en WAL peut échouer immédiatement en SQLITE_BUSY (le busy_timeout ne s'y applique pas)
        // quand plusieurs connexions ouvrent un fichier neuf en même temps : on réessaie brièvement.
        let mut tries = 0;
        loop {
            match conn.pragma_update(None, "journal_mode", "WAL") {
                Ok(()) => break,
                Err(_) if tries < 200 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(db(e)),
            }
        }
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(db)?;
        migrate(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Version de schéma de la base.
    pub fn schema_version(&self) -> Result<i64> {
        self.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db)
    }

    /// Enregistre un objet. Idempotent : si le hash existe déjà, seules les dates sont rafraîchies
    /// (chemin, taille et références sont conservés).
    pub fn insert(&self, sha256: &str, rel_path: &str, size: u64) -> Result<()> {
        check_hash(sha256)?;
        let size = i64::try_from(size).map_err(|_| Error::Invalid("taille trop grande".into()))?;
        let t = now();
        self.lock()
            .execute(
                "INSERT INTO objects (sha256, rel_path, size, refs, created_at, last_used)
                 VALUES (?1, ?2, ?3, 0, ?4, ?4)
                 ON CONFLICT(sha256) DO UPDATE SET last_used = excluded.last_used",
                params![sha256, rel_path, size, t],
            )
            .map_err(db)?;
        Ok(())
    }

    pub fn get(&self, sha256: &str) -> Result<Option<Entry>> {
        check_hash(sha256)?;
        self.lock()
            .query_row(&format!("SELECT {COLS} FROM objects WHERE sha256 = ?1"), params![sha256], row_to_entry)
            .optional()
            .map_err(db)
    }

    pub fn contains(&self, sha256: &str) -> Result<bool> {
        check_hash(sha256)?;
        self.lock()
            .query_row("SELECT 1 FROM objects WHERE sha256 = ?1", params![sha256], |_| Ok(()))
            .optional()
            .map(|o| o.is_some())
            .map_err(db)
    }

    /// Rafraîchit `last_used` sans toucher aux références : un objet réutilisé depuis le cache reste protégé du
    /// balayage (par son âge) le temps que l'installation le lie. Sans effet si l'objet est absent.
    pub fn touch(&self, sha256: &str) -> Result<()> {
        check_hash(sha256)?;
        self.lock()
            .execute("UPDATE objects SET last_used = ?2 WHERE sha256 = ?1", params![sha256, now()])
            .map_err(db)?;
        Ok(())
    }

    /// Incrémente le compteur de références ; renvoie la nouvelle valeur. `NotFound` si absent.
    pub fn add_ref(&self, sha256: &str) -> Result<u32> {
        self.bump(sha256, "refs + 1")
    }

    /// Décrémente le compteur (plancher à 0) ; renvoie la nouvelle valeur. `NotFound` si absent.
    pub fn release_ref(&self, sha256: &str) -> Result<u32> {
        self.bump(sha256, "MAX(refs - 1, 0)")
    }

    fn bump(&self, sha256: &str, expr: &str) -> Result<u32> {
        check_hash(sha256)?;
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        let n = tx
            .execute(
                &format!("UPDATE objects SET refs = {expr}, last_used = ?2 WHERE sha256 = ?1"),
                params![sha256, now()],
            )
            .map_err(db)?;
        if n == 0 {
            return Err(Error::NotFound(format!("objet {sha256}")));
        }
        let refs: i64 =
            tx.query_row("SELECT refs FROM objects WHERE sha256 = ?1", params![sha256], |r| r.get(0)).map_err(db)?;
        tx.commit().map_err(db)?;
        Ok(refs.max(0) as u32)
    }

    /// Tous les objets de l'index, du plus ancien au plus récent.
    pub fn all(&self) -> Result<Vec<Entry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM objects ORDER BY last_used, sha256")).map_err(db)?;
        let rows = stmt.query_map([], row_to_entry).map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Objets sans référence (candidats au GC), du plus ancien au plus récent.
    pub fn unreferenced(&self) -> Result<Vec<Entry>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(&format!("SELECT {COLS} FROM objects WHERE refs = 0 ORDER BY last_used, sha256"))
            .map_err(db)?;
        let rows = stmt.query_map([], row_to_entry).map_err(db)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
    }

    /// Supprime l'entrée ; renvoie vrai si elle existait.
    pub fn remove(&self, sha256: &str) -> Result<bool> {
        check_hash(sha256)?;
        let n = self.lock().execute("DELETE FROM objects WHERE sha256 = ?1", params![sha256]).map_err(db)?;
        Ok(n > 0)
    }

    /// Remplace les compteurs de références par ceux de `live` (hash -> nombre de liens trouvés sur disque) ;
    /// toute entrée absente de `live` passe à 0. Une seule transaction. `last_used` n'est pas touché : l'âge
    /// d'un objet délié continue de compter depuis sa dernière activité. Renvoie le nombre de compteurs modifiés.
    pub fn reconcile_refs(&self, live: &std::collections::HashMap<String, u32>) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
        let mut changed = 0;
        {
            let shas: Vec<String> = {
                let mut stmt = tx.prepare("SELECT sha256 FROM objects").map_err(db)?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(db)?;
                rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)?
            };
            let mut upd = tx.prepare("UPDATE objects SET refs = ?2 WHERE sha256 = ?1 AND refs <> ?2").map_err(db)?;
            for sha in shas {
                let n = i64::from(live.get(&sha).copied().unwrap_or(0));
                changed += upd.execute(params![sha, n]).map_err(db)?;
            }
        }
        tx.commit().map_err(db)?;
        Ok(changed)
    }

    /// Somme des tailles de tous les objets indexés.
    pub fn total_size(&self) -> Result<u64> {
        let total: i64 =
            self.lock().query_row("SELECT COALESCE(SUM(size), 0) FROM objects", [], |r| r.get(0)).map_err(db)?;
        Ok(total.max(0) as u64)
    }
}

/// Migrations transactionnelles (verrou `IMMEDIATE`, version relue sous verrou : sûr si plusieurs
/// connexions s'ouvrent en même temps ; un crash en cours de migration annule tout).
fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db)?;
    let mut version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db)?;
    if version > SCHEMA_VERSION {
        return Err(Error::Other(format!("index du magasin : schéma v{version} plus récent que v{SCHEMA_VERSION}")));
    }
    if version < 1 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS objects (
                sha256   TEXT PRIMARY KEY NOT NULL,
                rel_path TEXT NOT NULL,
                size     INTEGER NOT NULL
            );",
        )
        .map_err(db)?;
        version = 1;
    }
    if version < 2 {
        let has = |col: &str| -> rusqlite::Result<bool> {
            tx.query_row("SELECT COUNT(*) FROM pragma_table_info('objects') WHERE name = ?1", params![col], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n > 0)
        };
        if !has("refs").map_err(db)? {
            tx.execute_batch("ALTER TABLE objects ADD COLUMN refs INTEGER NOT NULL DEFAULT 0;").map_err(db)?;
        }
        for col in ["created_at", "last_used"] {
            if !has(col).map_err(db)? {
                tx.execute_batch(&format!("ALTER TABLE objects ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0;"))
                    .map_err(db)?;
            }
        }
        tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_objects_refs ON objects(refs);").map_err(db)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(db)?;
    tx.commit().map_err(db)
}

#[cfg(test)]
mod tests;
