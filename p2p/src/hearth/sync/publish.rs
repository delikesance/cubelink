//! Publication d'un dossier dans le magasin et parcours du dossier.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use futures_util::StreamExt;
use iroh_blobs::api::blobs::{AddPathOptions, BlobStatus, ImportMode};
use iroh_blobs::format::collection::Collection;
use iroh_blobs::{BlobFormat, Hash, HashAndFormat};

use super::{
    check_collisions, check_world_path, collision_key, io_err, is_excluded, store_err, tag_name, ImportedFile,
    PublishedWorld, Stamp, SyncError, WorldStore, IMPORT_PARALLELISM, MAX_WORLD_DEPTH, MAX_WORLD_FILES, RACY_WINDOW,
};
use crate::hearth::model::GroupId;
use crate::util::lock;

impl WorldStore {
    /// Publie le contenu de `dir` comme collection du groupe `group`. L'appelant a arrêté l'écriture du monde
    /// (`save-off` + `save-all flush`, ou jeu arrêté). La collection est étiquetée (protégée du ramasse-miettes) et
    /// servie aux membres du groupe.
    pub async fn publish_dir(&self, group: &GroupId, dir: &Path) -> Result<PublishedWorld, SyncError> {
        let scan_dir = dir.to_path_buf();
        let scanned = tokio::task::spawn_blocking(move || scan_world(&scan_dir))
            .await
            .map_err(|e| SyncError::Invalid(format!("parcours interrompu : {e}")))??;
        if scanned.files.is_empty() {
            return Err(SyncError::Invalid("le dossier du monde est vide".into()));
        }
        let started = SystemTime::now();

        // Import (en parallèle borné) ; les étiquettes temporaires gardent les blobs jusqu'à l'étiquette de la
        // collection.
        let results: Vec<Result<ImportedFile, SyncError>> =
            futures_util::stream::iter(scanned.files.into_iter().map(|f| {
                let this = self.clone();
                async move { this.import_file(f, started).await }
            }))
            .buffer_unordered(IMPORT_PARALLELISM)
            .collect()
            .await;
        let mut entries: Vec<(String, Hash, u64)> = Vec::new();
        let mut keep = Vec::new();
        let mut imported = 0usize;
        for r in results {
            let f = r?;
            imported += usize::from(f.fresh);
            entries.push((f.rel, f.hash, f.size));
            keep.push(f.tag);
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let total_size: u64 = entries.iter().map(|e| e.2).sum();
        let files = entries.len();
        let collection: Collection = entries.into_iter().map(|(n, h, _)| (n, h)).collect();
        let root_tag = collection.store(self.store()).await.map_err(store_err)?;
        let root = root_tag.hash();
        self.store().tags().set(tag_name(group, &root), HashAndFormat::hash_seq(root)).await.map_err(store_err)?;
        self.inner.index.register(*group, root);
        drop(keep);
        drop(root_tag);
        Ok(PublishedWorld {
            collection: *root.as_bytes(),
            total_size,
            files,
            imported,
            skipped_unsafe: scanned.skipped_unsafe,
        })
    }

    /// Importe un fichier (ou réutilise le blob déjà importé d'un fichier inchangé).
    async fn import_file(&self, f: ScannedFile, started: SystemTime) -> Result<ImportedFile, SyncError> {
        let cached = lock(&self.inner.stamps).get(&f.path).cloned();
        if let Some(s) = cached.filter(|s| s.size == f.size && s.mtime == f.mtime) {
            if let Ok(BlobStatus::Complete { size }) = self.store().blobs().status(s.hash).await {
                if size == s.size {
                    let tag = self.store().tags().temp_tag(HashAndFormat::raw(s.hash)).await.map_err(store_err)?;
                    return Ok(ImportedFile { rel: f.rel, hash: s.hash, size, fresh: false, tag });
                }
            }
        }
        let tag = self
            .store()
            .blobs()
            .add_path_with_opts(AddPathOptions {
                path: f.path.clone(),
                format: BlobFormat::Raw,
                mode: ImportMode::Copy,
            })
            .temp_tag()
            .await
            .map_err(|e| SyncError::Store(format!("import de {} : {e}", f.rel)))?;
        let hash = tag.hash();
        // La taille est celle du blob importé (le fichier a pu changer depuis le parcours).
        let size = match self.store().blobs().status(hash).await.map_err(store_err)? {
            BlobStatus::Complete { size } => size,
            _ => return Err(SyncError::Store(format!("import de {} incomplet", f.rel))),
        };
        // Un fichier modifié à l'instant même peut encore changer sans que sa date bouge : pas de mémorisation.
        let calm = f.mtime.checked_add(RACY_WINDOW).is_some_and(|t| t < started);
        if calm && size == f.size {
            lock(&self.inner.stamps).insert(f.path, Stamp { size, mtime: f.mtime, hash });
        }
        Ok(ImportedFile { rel: f.rel, hash, size, fresh: true, tag })
    }
}

// ---------------------------------------------------------------------------------------------------------
// Parcours du dossier
// ---------------------------------------------------------------------------------------------------------

pub(super) struct ScannedFile {
    pub(super) rel: String,
    pub(super) path: PathBuf,
    pub(super) size: u64,
    pub(super) mtime: SystemTime,
}

pub(super) struct Scanned {
    pub(super) files: Vec<ScannedFile>,
    pub(super) skipped_unsafe: Vec<String>,
}

/// Liste les fichiers du monde : jamais de lien symbolique, exclusions, chemins validés, bornes.
/// Collisions de casse ou d'Unicode : garde le fichier au mtime le plus récent et signale l'autre. Un fichier qui est
/// aussi le dossier d'un autre est signalé.
pub(super) fn exclude_collisions(out: &mut Scanned) {
    let mut files = std::mem::take(&mut out.files);
    files.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.rel.cmp(&b.rel)));
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for f in files {
        if seen.insert(collision_key(&f.rel)) {
            kept.push(f);
        } else {
            out.skipped_unsafe.push(f.rel);
        }
    }
    let mut dirs = HashSet::new();
    for f in &kept {
        let key = collision_key(&f.rel);
        let mut prefix = String::new();
        let parts: Vec<&str> = key.split('/').collect();
        for seg in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            dirs.insert(prefix.clone());
        }
    }
    for f in kept {
        if dirs.contains(&collision_key(&f.rel)) {
            out.skipped_unsafe.push(f.rel);
        } else {
            out.files.push(f);
        }
    }
}

pub(super) fn scan_world(root: &Path) -> Result<Scanned, SyncError> {
    let mut out = Scanned { files: Vec::new(), skipped_unsafe: Vec::new() };
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        if depth >= MAX_WORLD_DEPTH {
            return Err(SyncError::Invalid("dossiers trop imbriqués".into()));
        }
        let rd = std::fs::read_dir(&dir).map_err(io_err(format!("lecture de {}", dir.display())))?;
        for entry in rd {
            let entry = entry.map_err(io_err(format!("lecture de {}", dir.display())))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let ft = entry.file_type().map_err(io_err(format!("lecture de {name}")))?;
            // Les liens symboliques ne sont jamais suivis : un lien ne doit pas faire sortir le monde de son dossier.
            if ft.is_symlink() {
                continue;
            }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if ft.is_dir() {
                stack.push((entry.path(), rel, depth + 1));
                continue;
            }
            if !ft.is_file() || is_excluded(&name) {
                continue;
            }
            if core_lib::mrpack::has_dangerous_ext(&rel) {
                out.skipped_unsafe.push(rel);
                continue;
            }
            // Un chemin invalide (par exemple non NFC) est exclu et signalé, il ne bloque pas la publication.
            if check_world_path(&rel).is_err() {
                out.skipped_unsafe.push(rel);
                continue;
            }
            if out.files.len() >= MAX_WORLD_FILES {
                return Err(SyncError::Invalid(format!("trop de fichiers (plus de {MAX_WORLD_FILES})")));
            }
            let meta = entry.metadata().map_err(io_err(format!("lecture de {rel}")))?;
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.files.push(ScannedFile { rel, path: entry.path(), size: meta.len(), mtime });
        }
    }
    exclude_collisions(&mut out);
    check_collisions(out.files.iter().map(|f| f.rel.as_str())).map_err(SyncError::Invalid)?;
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out.skipped_unsafe.sort();
    Ok(out)
}
