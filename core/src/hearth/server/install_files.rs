//! Fichiers de l'installation : téléchargements bornés, écriture atomique, installateurs.

use super::install_types::{InstalledServer, INSTALLER_TIMEOUT, RECORD_FILE};
use super::*;

/// Trouve comment lancer un serveur Forge ou NeoForge installé : fichier d'arguments (1.17+) ou jar (plus ancien).
/// Rend `(arguments Java, fichiers requis)`.
pub fn detect_forge_launch(dir: &Path, loader: Loader, mc: &str, version: &str) -> Option<(Vec<String>, Vec<String>)> {
    let platform = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
    let rel = match loader {
        Loader::Forge => format!("libraries/net/minecraftforge/forge/{mc}-{version}/{platform}"),
        Loader::NeoForge => format!("libraries/net/neoforged/neoforge/{version}/{platform}"),
        _ => return None,
    };
    if dir.join(&rel).is_file() {
        return Some((vec![format!("@{rel}"), "nogui".into()], vec![rel]));
    }
    // Forge ancien (1.12 à 1.16) : un jar à la racine, lancé avec `-jar`.
    let mut jars: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l.starts_with("forge-") && l.ends_with(".jar") && !l.contains("installer") && !l.contains("shim")
        })
        .collect();
    jars.sort();
    // `forge-<mc>-<ver>.jar` avant `-universal`.
    let jar = jars.iter().find(|n| !n.to_ascii_lowercase().contains("universal")).or(jars.first())?.clone();
    Some((vec!["-jar".into(), jar.clone(), "nogui".into()], vec![jar]))
}

pub(super) async fn read_record(dir: &Path) -> Option<InstalledServer> {
    let bytes = tokio::fs::read(dir.join(RECORD_FILE)).await.ok()?;
    let mut rec: InstalledServer = serde_json::from_slice(&bytes).ok()?;
    // Le dossier de l'enregistrement peut avoir été déplacé : celui de l'appelant fait foi.
    rec.dir = dir.to_path_buf();
    Some(rec)
}

/// Retire ce qui vient d'une installation précédente (jars à la racine, `libraries`, `versions`, `.fabric`).
/// Le monde, les mods, la configuration, `eula.txt` et `server.properties` restent.
pub(super) async fn remove_install_artifacts(dir: &Path) -> Result<()> {
    let mut rd = tokio::fs::read_dir(dir).await?;
    while let Some(e) = rd.next_entry().await? {
        let name = e.file_name().to_string_lossy().into_owned();
        let ty = e.file_type().await?;
        let is_jar = ty.is_file() && name.to_ascii_lowercase().ends_with(".jar");
        let is_dir = ty.is_dir() && matches!(name.as_str(), "libraries" | "versions" | ".fabric" | ".installateur");
        let is_record = ty.is_file() && (name == RECORD_FILE || name == "fabric-server-launcher.properties");
        if is_jar || is_record {
            tokio::fs::remove_file(e.path()).await?;
        } else if is_dir {
            tokio::fs::remove_dir_all(e.path()).await?;
        }
    }
    Ok(())
}

/// Exécute un installeur Java (sans fenêtre de console) ; en cas d'échec, l'erreur porte la fin de sa sortie.
pub(super) async fn run_installer(java: &Path, args: &[String], cwd: &Path) -> Result<()> {
    let mut cmd = Command::new(java);
    cmd.args(args).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(INSTALLER_TIMEOUT, cmd.output())
        .await
        .map_err(|_| Error::Other("l'installeur du serveur met trop de temps (20 min)".into()))?
        .map_err(|e| Error::Other(format!("impossible de lancer Java : {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    let tail: Vec<&str> = text.lines().rev().take(12).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(Error::Other(format!("l'installeur du serveur a échoué ({}) :\n{}", out.status, tail.join("\n"))))
}

pub(super) fn require_https(url: &str, reference: &str) -> Result<()> {
    // Le serveur de test local est en `http` : on accepte le schéma de l'adresse de référence.
    let ok = url.starts_with("https://") || (reference.starts_with("http://") && url.starts_with("http://"));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("adresse de téléchargement refusée : {url}")))
    }
}

/// GET en mémoire borné à `limit` octets (en-tête `Content-Length` puis flux).
pub(super) async fn get_limited(http: &reqwest::Client, url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut resp = http.get(url).send().await.map_err(|e| Error::Network(e.to_string()))?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Err(Error::NotFound(url.to_string()));
    }
    if !status.is_success() {
        return Err(Error::Network(format!("HTTP {} pour {url}", status.as_u16())));
    }
    if resp.content_length().is_some_and(|l| l > limit) {
        return Err(Error::Invalid(format!("réponse trop volumineuse pour {url}")));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| Error::Network(e.to_string()))? {
        if (out.len() + chunk.len()) as u64 > limit {
            return Err(Error::Invalid(format!("réponse trop volumineuse pour {url}")));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub(in crate::hearth) async fn write_atomic(dest: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    tokio::fs::write(&tmp, data).await?;
    if let Err(e) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e.into());
    }
    Ok(())
}

pub(super) async fn file_sha1_matches(path: &Path, sha1: &str) -> bool {
    match tokio::fs::read(path).await {
        Ok(b) => sha1_hex(&b) == sha1,
        Err(_) => false,
    }
}
