//! Journal de reprise sur disque, fichiers partiels et purge des orphelins.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use core_lib::store::hash::sha256_reader;
use core_lib::store::index::object_rel_path;
use core_lib::types::{Error, Result};
use serde::{Deserialize, Serialize};

use super::JOURNAL_VERSION;
use crate::transfer::lock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct DoneEntry {
    pub(super) sha256: String,
    pub(super) size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Partial {
    pub(super) sha256: String,
    /// Longueur du préfixe à l'écriture du journal.
    pub(super) offset: u64,
    /// sha256 de ces `offset` premiers octets : vérifié avant toute reprise.
    pub(super) prefix_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Journal {
    pub(super) version: u32,
    pub(super) id: String,
    pub(super) peer: String,
    pub(super) updated_unix: u64,
    pub(super) done: Vec<DoneEntry>,
    pub(super) partials: Vec<Partial>,
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn journal_dir(store_root: &Path) -> PathBuf {
    store_root.join(".transfers")
}

pub(super) fn journal_path(store_root: &Path, id: &str) -> PathBuf {
    journal_dir(store_root).join(format!("{id}.json"))
}

pub(super) fn part_path(store_root: &Path, sha256: &str) -> PathBuf {
    store_root.join(".tmp").join(format!("{sha256}.resume.part"))
}

pub(super) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{:08x}", rand::random::<u32>()));
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(res?)
}

/// Lit un journal ; corrompu, d'une autre version ou d'un autre identifiant : `None`.
pub(super) fn load_journal(path: &Path, id: &str) -> Option<Journal> {
    let data = std::fs::read(path).ok()?;
    let j: Journal = serde_json::from_slice(&data).ok()?;
    (j.version == JOURNAL_VERSION && j.id == id).then_some(j)
}

/// Re-hache les `offset` premiers octets de `path` ; si le hash correspond, tronque à `offset`.
pub(super) fn verify_and_truncate(path: &Path, offset: u64, expected: &str) -> Result<bool> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    if f.metadata()?.len() < offset {
        return Ok(false);
    }
    if sha256_reader((&f).take(offset))? != expected {
        return Ok(false);
    }
    f.set_len(offset)?;
    Ok(true)
}

pub(super) fn prefix_hash(path: &Path, len: u64) -> Result<String> {
    sha256_reader(std::fs::File::open(path)?.take(len))
}

/// Un seul transfert actif par journal (donc par identifiant et magasin).
static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub(super) struct ActiveGuard(PathBuf);

impl ActiveGuard {
    pub(super) fn acquire(path: PathBuf) -> Result<Self> {
        if lock(&ACTIVE).insert(path.clone()) {
            Ok(Self(path))
        } else {
            Err(Error::Invalid("un transfert est déjà actif pour cet identifiant".into()))
        }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        lock(&ACTIVE).remove(&self.0);
    }
}

/// Purge les journaux (et partiels associés) plus vieux que `max_age`, hors transferts actifs, ainsi que
/// les partiels orphelins du même âge. Retourne le nombre de journaux supprimés.
pub fn purge_orphans(store_root: &Path, max_age: Duration) -> Result<usize> {
    let old = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > max_age)
    };
    let mut removed = 0;
    if let Ok(rd) = std::fs::read_dir(journal_dir(store_root)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") || lock(&ACTIVE).contains(&p) || !old(&p) {
                continue;
            }
            if let Some(j) = std::fs::read(&p).ok().and_then(|d| serde_json::from_slice::<Journal>(&d).ok()) {
                for part in &j.partials {
                    if object_rel_path(&part.sha256).is_ok() {
                        let _ = std::fs::remove_file(part_path(store_root, &part.sha256));
                    }
                }
            }
            if std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(store_root.join(".tmp")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.to_string_lossy().ends_with(".resume.part") && old(&p) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    Ok(removed)
}
