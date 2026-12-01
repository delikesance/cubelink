//! Lecture et écriture atomiques des fichiers du groupe.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rand::Rng;
use serde::Deserialize;

use super::{io_err, StoreError, MAX_FILE_BYTES};
use crate::hearth::model::{GroupState, ModelError, SignedOp, MAX_OPS};
use crate::presence::PeerKey;

/// `fsync` du dossier parent (Unix) pour que le `rename` survive à une coupure ; sans effet sous Windows.
pub(super) fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Écrit `data` dans `path` de façon atomique (fichier temporaire voisin, `fsync`, `rename`).
pub(super) fn write_atomic(path: &Path, data: &[u8], private: bool) -> io::Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("fichier");
    let tmp =
        path.with_file_name(format!(".{name}.tmp-{:016x}", rand::rand_core::UnwrapErr(rand::rngs::SysRng).next_u64()));
    let write = || -> io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        sync_parent(path)
    };
    let r = write();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Lit un fichier d'au plus `max` octets.
pub(super) fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, StoreError> {
    let meta = fs::metadata(path).map_err(io_err(format!("lecture de {}", path.display())))?;
    if meta.len() > max {
        return Err(StoreError::Corrupt(format!("{} est trop gros ({} octets)", path.display(), meta.len())));
    }
    fs::read(path).map_err(io_err(format!("lecture de {}", path.display())))
}

pub(super) fn json_line(op: &SignedOp) -> Vec<u8> {
    // Types simples (chaînes, entiers, énumérations) : la sérialisation ne peut pas échouer.
    let mut v = serde_json::to_vec(op).expect("sérialisation JSON de types simples");
    v.push(b'\n');
    v
}

pub(super) fn parse_ops(bytes: &[u8]) -> Result<Vec<SignedOp>, StoreError> {
    let mut ops = Vec::new();
    for (i, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if ops.len() >= MAX_OPS {
            return Err(StoreError::Model(ModelError::TooManyOps));
        }
        let op: SignedOp = serde_json::from_slice(line)
            .map_err(|e| StoreError::Corrupt(format!("ops.jsonl, ligne {} : {e}", i + 1)))?;
        ops.push(op);
    }
    Ok(ops)
}

/// Ensemble des membres que le groupe a eus un jour (pour relire les versions d'anciens membres).
pub(super) fn ever_members(ops: &[SignedOp]) -> Result<BTreeSet<PeerKey>, ModelError> {
    let (first, rest) = ops.split_first().ok_or(ModelError::EmptyChain)?;
    let mut state = GroupState::from_create(first)?;
    let mut all = state.members.clone();
    for op in rest {
        state.apply(op)?;
        all.extend(state.members.iter().copied());
    }
    Ok(all)
}

/// Fichiers `*.json` d'un dossier (au plus `max`), sans les temporaires.
pub(super) fn json_files(dir: &Path, max: usize) -> Result<Vec<(PathBuf, String)>, StoreError> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(format!("lecture de {}", dir.display()))(e)),
    };
    let mut out = Vec::new();
    for entry in rd.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !name.ends_with(".json") || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if out.len() >= max {
            break;
        }
        out.push((entry.path(), name));
    }
    out.sort();
    Ok(out)
}

pub(super) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let bytes = read_bounded(path, MAX_FILE_BYTES).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| format!("JSON invalide : {e}"))
}
