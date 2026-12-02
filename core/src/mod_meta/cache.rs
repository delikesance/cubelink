//! Cache mémoire des métadonnées de jar (chemin + empreinte).

use super::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// Repli d'un jar imbriqué illisible : (artifact, version).
pub(super) type Nested = (String, Option<String>);

pub(super) type Cache = Mutex<HashMap<String, (String, Option<Arc<JarMeta>>)>>;
pub(super) static CACHE: OnceLock<Cache> = OnceLock::new();

pub(super) fn stamp(meta: &std::fs::Metadata) -> String {
    let ns =
        meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    format!("{}-{ns}", meta.len())
}

/// Métadonnées du jar `path` (cache chemin + taille + date). `None` si le jar est illisible.
pub fn jar_meta(path: &Path) -> Option<Arc<JarMeta>> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let key = path.display().to_string();
    let st = stamp(&meta);
    let cache = CACHE.get_or_init(Default::default);
    if let Some((s, v)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if *s == st {
            return v.clone();
        }
    }
    let v = read_jar(path).map(Arc::new);
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (st, v.clone()));
    v
}
