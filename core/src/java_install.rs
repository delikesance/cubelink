//! Tâche J2 : téléchargement et installation d'un JRE Adoptium (sha256 + taille vérifiés,
//! extraction zip sécurisée, renommage atomique vers `<java_root>/jre-<major>`).
//!
//! Archives : `.zip` (Windows) et `.tar.gz` (Linux), mêmes garde-fous (chemins, tailles, liens).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::types::{Error, Result};

pub const DEFAULT_ADOPTIUM_URL: &str = "https://api.adoptium.net";
/// Versions majeures supportées.
pub const SUPPORTED_MAJORS: [u32; 4] = [8, 17, 21, 25];

const MAX_ENTRIES: usize = 50_000;
const MAX_FILE_BYTES: u64 = 1 << 30;
const MAX_TOTAL_BYTES: u64 = 2 << 30;
const MAX_DOWNLOAD_BYTES: u64 = 512 << 20;
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JrePackage {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub filename: String,
    /// Version majeure demandée (ajoutée pour que `install` sache où installer).
    pub major: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledJava {
    pub home: PathBuf,
    pub java_exe: PathBuf,
    pub major: u32,
}

/// Vérifie qu'un exécutable Java fonctionne et renvoie sa version majeure.
pub trait JavaProbe: Send + Sync {
    fn probe(&self, java_exe: &Path) -> Option<u32>;
}

/// Sonde réelle : lance `java -version` avec un délai maximal.
pub struct ProcessProbe;

impl JavaProbe for ProcessProbe {
    fn probe(&self, java_exe: &Path) -> Option<u32> {
        let (tx, rx) = std::sync::mpsc::channel();
        let exe = java_exe.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(crate::java::probe_with(&exe, crate::java::run_java_version).map(|i| i.major));
        });
        rx.recv_timeout(PROBE_TIMEOUT).ok().flatten()
    }
}

/// Nom d'OS Adoptium de la machine courante.
pub fn host_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

/// Architecture Adoptium de la machine courante.
pub fn host_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    }
}

fn net(e: reqwest::Error) -> Error {
    crate::http::net_error(e)
}

fn java_exe_rel() -> &'static str {
    if cfg!(windows) {
        "bin/java.exe"
    } else {
        "bin/java"
    }
}

#[derive(Deserialize)]
struct Asset {
    binary: Binary,
}
#[derive(Deserialize)]
struct Binary {
    package: Package,
}
#[derive(Deserialize)]
struct Package {
    link: String,
    size: u64,
    checksum: String,
    #[serde(default)]
    name: Option<String>,
}

/// Interroge l'API Adoptium (URL de base par défaut).
pub async fn resolve_package(major: u32, os: &str, arch: &str) -> Result<JrePackage> {
    resolve_package_from(DEFAULT_ADOPTIUM_URL, major, os, arch).await
}

/// Version majeure réellement installable pour une exigence donnée. Mojang demande Java 16
/// pour Minecraft 1.17.x, mais Adoptium ne publie pas de JRE 16 : le JRE 17 lance 1.17 sans souci.
pub fn installable_major(required: u32) -> u32 {
    if required == 16 {
        17
    } else {
        required
    }
}

/// Variante à URL de base injectable (tests). Une exigence de Java 16 est servie par le JRE 17
/// (voir `installable_major`) : le `JrePackage` rendu porte alors `major == 17`.
pub async fn resolve_package_from(base_url: &str, major: u32, os: &str, arch: &str) -> Result<JrePackage> {
    let major = installable_major(major);
    if !SUPPORTED_MAJORS.contains(&major) {
        return Err(Error::Invalid(format!("version Java {major} non supportée (8, 17, 21, 25)")));
    }
    if !matches!(os, "windows" | "linux" | "mac") || !matches!(arch, "x64" | "aarch64") {
        return Err(Error::Invalid(format!("plateforme {os}/{arch} non supportée")));
    }
    let url = format!("{}/v3/assets/latest/{major}/hotspot", base_url.trim_end_matches('/'));
    let resp = crate::http::client()
        .get(&url)
        .query(&[("architecture", arch), ("image_type", "jre"), ("os", os)])
        .send()
        .await
        .map_err(net)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound(format!("JRE {major} {os}/{arch}")));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("Adoptium : HTTP {status}")));
    }
    let assets: Vec<Asset> = resp.json().await.map_err(net)?;
    let p =
        assets.into_iter().next().ok_or_else(|| Error::NotFound(format!("JRE {major} {os}/{arch}")))?.binary.package;
    let filename =
        p.name.filter(|n| !n.is_empty()).or_else(|| p.link.rsplit('/').next().map(str::to_owned)).unwrap_or_default();
    Ok(JrePackage { url: p.link, size: p.size, sha256: p.checksum.to_ascii_lowercase(), filename, major })
}

/// Installe avec la sonde réelle.
pub async fn install<F>(
    package: &JrePackage,
    java_root: &Path,
    progress: F,
    cancel: Arc<AtomicBool>,
) -> Result<InstalledJava>
where
    F: Fn(u64, u64) + Send + Sync,
{
    install_with(package, java_root, progress, cancel, Arc::new(ProcessProbe)).await
}

/// Supprime un dossier à la sortie (échec ou annulation).
struct Cleanup(Vec<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(p);
            } else {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::SeqCst) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Installation avec sonde injectable. Idempotente : une installation valide est renvoyée telle quelle.
pub async fn install_with<F>(
    package: &JrePackage,
    java_root: &Path,
    progress: F,
    cancel: Arc<AtomicBool>,
    probe: Arc<dyn JavaProbe>,
) -> Result<InstalledJava>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let major = package.major;
    if !SUPPORTED_MAJORS.contains(&major) {
        return Err(Error::Invalid(format!("version Java {major} non supportée")));
    }
    let lower = package.filename.to_ascii_lowercase();
    let targz = lower.ends_with(".tar.gz") || lower.ends_with(".tgz");
    if !targz && !lower.ends_with(".zip") {
        return Err(Error::Invalid(format!("format d'archive inconnu : {}", package.filename)));
    }
    check(&cancel)?;

    let final_dir = java_root.join(format!("jre-{major}"));
    let final_exe = final_dir.join(java_exe_rel());
    if final_exe.is_file() {
        let p = probe.clone();
        let exe = final_exe.clone();
        let found =
            tokio::task::spawn_blocking(move || p.probe(&exe)).await.map_err(|e| Error::Other(e.to_string()))?;
        if found == Some(major) {
            return Ok(InstalledJava { home: final_dir, java_exe: final_exe, major });
        }
    }

    tokio::fs::create_dir_all(java_root).await?;
    let tag = std::process::id();
    let part = java_root.join(format!(".jre-{major}.{tag}.download"));
    let staging = java_root.join(format!(".jre-{major}.{tag}.staging"));
    let _guard = Cleanup(vec![part.clone(), staging.clone()]);
    let _ = tokio::fs::remove_dir_all(&staging).await;

    download(&crate::http::client(), package, &part, &progress, &cancel).await?;

    let (zip_path, stage, c2) = (part.clone(), staging.clone(), cancel.clone());
    let home_in_stage = tokio::task::spawn_blocking(move || {
        if targz {
            extract_tar_gz(&zip_path, &stage, &c2)
        } else {
            extract_zip(&zip_path, &stage, &c2)
        }
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))??;
    check(&cancel)?;

    let exe_in_stage = home_in_stage.join(java_exe_rel());
    if !exe_in_stage.is_file() {
        return Err(Error::Invalid(format!("{} absent de l'archive", java_exe_rel())));
    }

    // Remplace une installation invalide existante, puis renomme atomiquement.
    if final_dir.exists() {
        tokio::fs::remove_dir_all(&final_dir).await?;
    }
    tokio::fs::rename(&home_in_stage, &final_dir).await?;

    let p = probe;
    let exe = final_exe.clone();
    let found = tokio::task::spawn_blocking(move || p.probe(&exe)).await.map_err(|e| Error::Other(e.to_string()))?;
    if found != Some(major) {
        let _ = tokio::fs::remove_dir_all(&final_dir).await;
        return Err(Error::Invalid(format!(
            "`java -version` inattendu après installation (attendu {major}, obtenu {found:?})"
        )));
    }
    Ok(InstalledJava { home: final_dir, java_exe: final_exe, major })
}

/// Attend `fut`, mais rend `Error::Cancelled` dès que `cancel` est levé (le futur est abandonné : la connexion se ferme).
async fn abortable<T>(cancel: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Result<T> {
    check(cancel)?;
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return Ok(r),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => check(cancel)?,
        }
    }
}

async fn download<F>(
    client: &reqwest::Client,
    package: &JrePackage,
    part: &Path,
    progress: &F,
    cancel: &AtomicBool,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    if package.size > MAX_DOWNLOAD_BYTES {
        return Err(Error::Invalid(format!("taille annoncée excessive : {}", package.size)));
    }
    let resp = abortable(cancel, client.get(&package.url).send()).await?.map_err(net)?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(Error::NotFound(package.url.clone()));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("{} : HTTP {status}", package.url)));
    }
    let mut file = tokio::fs::File::create(part).await?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut stream = resp.bytes_stream();
    // Un corps qui ne vient plus ne retient pas l'annulation : on la surveille aussi pendant l'attente du morceau.
    while let Some(chunk) = abortable(cancel, stream.next()).await? {
        check(cancel)?;
        let chunk = chunk.map_err(net)?;
        done += chunk.len() as u64;
        if done > package.size.max(1) {
            return Err(Error::Integrity {
                expected: format!("{} octets", package.size),
                actual: format!(">{} octets", package.size),
            });
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await?;
        progress(done, package.size);
    }
    tokio::io::AsyncWriteExt::flush(&mut file).await?;
    drop(file);
    check(cancel)?;
    if done != package.size {
        return Err(Error::Integrity {
            expected: format!("{} octets", package.size),
            actual: format!("{done} octets"),
        });
    }
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&package.sha256) {
        return Err(Error::Integrity { expected: package.sha256.to_ascii_lowercase(), actual });
    }
    Ok(())
}

/// Extrait le zip dans `dest` et renvoie le dossier « home » (racine ou unique sous-dossier contenant `bin/java`).
fn extract_zip(archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<PathBuf> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("zip invalide : {e}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::Invalid(format!("trop d'entrées dans l'archive : {}", zip.len())));
    }
    std::fs::create_dir_all(dest)?;
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    for i in 0..zip.len() {
        check(cancel)?;
        let mut entry = zip.by_index(i).map_err(|e| Error::Invalid(format!("zip invalide : {e}")))?;
        let rel = entry.enclosed_name().ok_or_else(|| {
            Error::Invalid(format!("chemin dangereux dans l'archive : {}", String::from_utf8_lossy(entry.name_raw())))
        })?;
        if rel.is_absolute() || rel.has_root() {
            return Err(Error::Invalid(format!(
                "chemin absolu dans l'archive : {}",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(Error::Invalid(format!(
                    "lien symbolique refusé : {}",
                    String::from_utf8_lossy(entry.name_raw())
                )));
            }
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(&out)?;
        let mut written: u64 = 0;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            total += n as u64;
            if written > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
                return Err(Error::Invalid("taille décompressée excessive".into()));
            }
            f.write_all(&buf[..n])?;
        }
    }
    find_home(dest)
}

/// Extrait un `.tar.gz` (JRE Linux) : droits d'exécution conservés, chemins confinés à `dest`,
/// liens ignorés (Adoptium n'en met que dans `legal/`), mêmes plafonds de taille que le zip.
fn extract_tar_gz(archive: &Path, dest: &Path, cancel: &AtomicBool) -> Result<PathBuf> {
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    tar.set_preserve_permissions(true);
    tar.set_overwrite(true);
    std::fs::create_dir_all(dest)?;
    let bad = |e: std::io::Error| Error::Invalid(format!("tar.gz invalide : {e}"));
    let mut total: u64 = 0;
    for (n, entry) in tar.entries().map_err(bad)?.enumerate() {
        check(cancel)?;
        if n >= MAX_ENTRIES {
            return Err(Error::Invalid("trop d'entrées dans l'archive".into()));
        }
        let mut entry = entry.map_err(bad)?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            continue;
        }
        let rel = entry.path().map_err(bad)?.into_owned();
        if rel.is_absolute() || rel.has_root() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(Error::Invalid(format!("chemin dangereux dans l'archive : {}", rel.display())));
        }
        let size = entry.header().size().map_err(bad)?;
        total += size;
        if size > MAX_FILE_BYTES || total > MAX_TOTAL_BYTES {
            return Err(Error::Invalid("taille décompressée excessive".into()));
        }
        // `unpack_in` refuse aussi tout chemin qui sortirait de `dest`.
        if !entry.unpack_in(dest).map_err(bad)? {
            return Err(Error::Invalid(format!("chemin dangereux dans l'archive : {}", rel.display())));
        }
    }
    find_home(dest)
}

/// Dossier « home » du JRE : `dest` ou son unique sous-dossier contenant `bin/java`.
fn find_home(dest: &Path) -> Result<PathBuf> {
    if dest.join(java_exe_rel()).is_file() {
        return Ok(dest.to_path_buf());
    }
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(dest)?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.retain(|d| d.join(java_exe_rel()).is_file());
    match dirs.len() {
        1 => Ok(dirs.remove(0)),
        _ => Err(Error::Invalid(format!("{} introuvable dans l'archive", java_exe_rel()))),
    }
}

#[cfg(test)]
mod tests;
