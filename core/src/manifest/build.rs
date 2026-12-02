//! Construction du manifeste d'une instance (parcours et hachage).

use super::*;
use crate::java::required_java_major;
use crate::types::{Error, Instance, Manifest, ManifestFile, Result, Sha256Hex};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::Path;

/// Génère le manifeste (rapport et progression ignorés).
pub fn build_manifest(instance: &Instance, game_dir: &Path, opts: &ManifestOptions) -> Result<Manifest> {
    build_manifest_with(instance, game_dir, opts, &mut |_| {}).map(|(m, _)| m)
}

/// Génère le manifeste avec rapport des fichiers ignorés et callback de progression.
pub fn build_manifest_with(
    instance: &Instance,
    game_dir: &Path,
    opts: &ManifestOptions,
    on_progress: &mut dyn FnMut(&ManifestProgress<'_>),
) -> Result<(Manifest, ManifestReport)> {
    let root = game_dir.canonicalize()?;
    let mut report = ManifestReport::default();
    let mut candidates: Vec<(String, std::path::PathBuf)> = Vec::new();

    let mut dirs = vec!["mods"];
    if opts.include_config {
        dirs.extend(["config", "kubejs", "defaultconfigs"]);
    }
    if opts.include_resourcepacks {
        dirs.push("resourcepacks");
    }
    if opts.include_shaderpacks {
        dirs.push("shaderpacks");
    }
    for d in dirs {
        let p = root.join(d);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => walk(&root, &p, d, d == "mods", &mut candidates, &mut report)?,
            Ok(_) => report.skipped.push((d.to_string(), "n'est pas un dossier".into())),
            Err(_) => {}
        }
    }

    candidates.retain(|(rel, _)| !GENERATED_DIRS.iter().any(|g| rel.starts_with(g)));
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let files_total = candidates.len();
    if files_total > MAX_FILES {
        return Err(Error::Invalid(format!("trop de fichiers partagés : {files_total} > {MAX_FILES}")));
    }
    let mut files = Vec::with_capacity(files_total);
    let mut total_bytes = 0u64;
    for (i, (rel, abs)) in candidates.iter().enumerate() {
        let base = total_bytes;
        let want_sha1 = rel.starts_with("mods/");
        let hashed = hash_stream(abs, want_sha1, &mut |file_bytes| {
            on_progress(&ManifestProgress {
                path: rel,
                file_bytes,
                total_bytes: base + file_bytes,
                files_done: i,
                files_total,
                file_done: false,
            })
        });
        let (sha256, sha1, cf_fingerprint, size) = match hashed {
            Ok(v) => v,
            // Fichier verrouillé par le jeu (partage 32, verrou d'octets 33) ou disparu : jamais bloquant pour le partage.
            Err(Error::Io(e)) if is_locked_or_gone(&e) => {
                report.skipped.push((rel.clone(), format!("illisible pour l'instant ({e})")));
                on_progress(&ManifestProgress {
                    path: rel,
                    file_bytes: 0,
                    total_bytes: base,
                    files_done: i + 1,
                    files_total,
                    file_done: true,
                });
                continue;
            }
            Err(e) => return Err(e),
        };
        total_bytes = base + size;
        on_progress(&ManifestProgress {
            path: rel,
            file_bytes: size,
            total_bytes,
            files_done: i + 1,
            files_total,
            file_done: true,
        });
        files.push(ManifestFile { path: rel.clone(), size, sha256, sha1, cf_fingerprint });
    }
    report.skipped.sort();

    let manifest = Manifest {
        name: instance.name.clone(),
        minecraft: instance.minecraft.clone(),
        loader: instance.loader.clone(),
        java_major: required_java_major(&instance.minecraft, opts.declared_java_major),
        files,
    };
    Ok((manifest, report))
}

/// SHA-256 (et, si `want_sha1` : SHA-1 et empreinte CurseForge) en une seule passe ; `progress` reçoit le
/// nombre d'octets lus.
pub(super) fn hash_stream(
    path: &Path,
    want_sha1: bool,
    progress: &mut dyn FnMut(u64),
) -> Result<(Sha256Hex, Option<String>, Option<u32>, u64)> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut sha1 = want_sha1.then(crate::unknown_mods::Sha1::new);
    // Octets non blancs (seuls comptés par l'empreinte CurseForge) ; abandonné au-delà du plafond.
    let mut cf_data: Option<Vec<u8>> = want_sha1.then(Vec::new);
    let mut buf = vec![0u8; CHUNK];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Some(s) = sha1.as_mut() {
            s.update(&buf[..n]);
        }
        size += n as u64;
        if size > crate::unknown_mods::MAX_CF_FINGERPRINT_BYTES {
            cf_data = None;
        }
        if let Some(d) = cf_data.as_mut() {
            d.extend(buf[..n].iter().filter(|b| !matches!(b, 9 | 10 | 13 | 32)));
        }
        progress(size);
    }
    let cf = cf_data.map(|d| crate::providers::curseforge_api::murmur2_fingerprint(&d));
    Ok((hex::encode(hasher.finalize()), sha1.map(|s| s.finish()), cf, size))
}

/// Erreurs d'E/S « le fichier est utilisé par le jeu » (Windows 32 partage, 33 verrou) ou « disparu entre-temps ».
pub(super) fn is_locked_or_gone(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32) | Some(33)) || e.kind() == std::io::ErrorKind::NotFound
}

pub(super) fn is_hidden(name: &str, meta: &fs::Metadata) -> bool {
    if name.starts_with('.') || name.eq_ignore_ascii_case("thumbs.db") || name.eq_ignore_ascii_case("desktop.ini") {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // HIDDEN (0x2) | SYSTEM (0x4)
        if meta.file_attributes() & 0x6 != 0 {
            return true;
        }
    }
    let _ = meta;
    false
}
