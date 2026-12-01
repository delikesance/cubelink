//! Préparation d'une instance : version vanilla, libraries, natives, assets, loader et Java.
//! Idempotent : tout ce qui est déjà présent et valide est sauté.

mod download;
mod java;
mod loader;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::java::required_java_major;
use core_lib::launch_args::LaunchVersion;
use core_lib::mojang::assets::{download_assets_with, fetch_asset_index, DownloadOptions};
use core_lib::mojang::libraries::{self, Arch, Os};
use core_lib::mojang::natives::extract_natives;
use core_lib::mojang::versions::{sha1_hex, VersionJson, VersionsClient};
use core_lib::types::{Error, Instance, Loader, LoaderSpec, Result};

use crate::state::Paths;
use download::{check_cancel, download_verified, get_bytes, http, write_atomic};
use loader::{install_loader, missing_libs};

pub(crate) use download::cancellable;
use java::resolve_java;
pub use java::JavaSetting;
pub use loader::{loader_key, resolve_loader_version};

pub type Progress = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct Prepared {
    pub java: PathBuf,
    pub version: LaunchVersion,
    pub libs_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub client_jar: PathBuf,
}

/// Chemin relatif sûr (pas d'absolu, `..`, `:` ni `\`).
pub fn safe_rel(p: &str) -> Result<()> {
    let bad = p.is_empty()
        || p.starts_with('/')
        || p.contains('\\')
        || p.contains(':')
        || p.split('/').any(|s| s.is_empty() || s == "..");
    if bad {
        Err(Error::Invalid("chemin de fichier refusé".into()))
    } else {
        Ok(())
    }
}

/// Caractères autorisés pour une version (Minecraft ou loader).
pub fn safe_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

pub fn versions_client() -> VersionsClient {
    match crate::test_hooks::hooks().manifest_url() {
        Some(u) => VersionsClient::with_manifest_url(u),
        None => VersionsClient::new(),
    }
}

/// JSON de version vanilla, mis en cache sous `versions/<id>/<id>.json`.
async fn vanilla_json(paths: &Paths, client: &reqwest::Client, mc: &str) -> Result<VersionJson> {
    let file = paths.versions.join(mc).join(format!("{mc}.json"));
    if let Ok(bytes) = tokio::fs::read(&file).await {
        if let Ok(v) = serde_json::from_slice::<VersionJson>(&bytes) {
            return Ok(v);
        }
    }
    let manifest = versions_client().fetch_manifest().await?;
    let entry = manifest.find(mc).map_err(|_| Error::NotFound(format!("version Minecraft {mc} inconnue")))?;
    let bytes = get_bytes(client, &entry.url).await?;
    let actual = sha1_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&entry.sha1) {
        return Err(Error::Integrity { expected: entry.sha1.to_lowercase(), actual });
    }
    let parsed: VersionJson =
        serde_json::from_slice(&bytes).map_err(|_| Error::Network("JSON de version invalide".into()))?;
    write_atomic(&file, &bytes).await?;
    Ok(parsed)
}

/// Prépare tout ce qu'il faut pour lancer `inst` (sans annulation possible : création, import, rejoindre un ami).
pub async fn ensure_game(
    paths: &Paths,
    inst: &Instance,
    java_setting: Option<JavaSetting>,
    progress: Progress,
) -> Result<Prepared> {
    ensure_game_with(paths, inst, java_setting, progress, Arc::new(AtomicBool::new(false))).await
}

/// Comme [`ensure_game`], mais `cancel` levé => `Error::Cancelled` : tout de suite pour les requêtes réseau (le futur est
/// abandonné), à l'étape suivante pour l'installation des processeurs du loader et l'extraction des natives (blocs bloquants,
/// courts ou idempotents, qu'on ne coupe jamais au milieu).
pub async fn ensure_game_with(
    paths: &Paths,
    inst: &Instance,
    java_setting: Option<JavaSetting>,
    progress: Progress,
    cancel: Arc<AtomicBool>,
) -> Result<Prepared> {
    check_cancel(&cancel)?;
    if !safe_version(&inst.minecraft) || (inst.loader.loader != Loader::Vanilla && !safe_version(&inst.loader.version))
    {
        return Err(Error::Invalid("version de Minecraft ou de loader invalide".into()));
    }
    let client = http()?;
    progress("Récupération de la version Minecraft…".into());
    let vanilla = cancellable(&cancel, vanilla_json(paths, &client, &inst.minecraft)).await?;

    progress("Recherche de Java…".into());
    let required = required_java_major(&inst.minecraft, vanilla.java_version.as_ref().map(|j| j.major_version));
    let java = resolve_java(paths, required, &inst.minecraft, java_setting.as_ref(), &cancel).await?;

    progress("Téléchargement du jeu…".into());
    let client_jar = paths.versions.join(&inst.minecraft).join(format!("{}.jar", inst.minecraft));
    let dl = &vanilla.downloads.client;
    cancellable(&cancel, download_verified(&client, &dl.url, &client_jar, Some(&dl.sha1), Some(dl.size))).await?;

    let spec = LoaderSpec { loader: inst.loader.loader, version: inst.loader.version.clone() };
    if spec.loader != Loader::Vanilla {
        progress("Installation du loader…".into());
    }
    let version = install_loader(paths, &client_jar, &inst.minecraft, &spec, &vanilla, &java, &cancel).await?;

    progress("Téléchargement des bibliothèques…".into());
    let raw_libs = match &version {
        LaunchVersion::Vanilla(v) => v.libraries.clone(),
        LaunchVersion::Merged(m) => m.libraries.clone(),
    };
    let libs = libraries::resolve(&raw_libs, Os::current(), Arch::current())?;
    cancellable(&cancel, missing_libs(&client, &libs, &paths.libraries)).await?;

    check_cancel(&cancel)?;
    let natives_dir = paths.natives.join(&inst.id);
    let (l, ld, nd) = (libs.clone(), paths.libraries.clone(), natives_dir.clone());
    tokio::task::spawn_blocking(move || extract_natives(&l, &ld, &nd))
        .await
        .map_err(|_| Error::Other("extraction des natives interrompue".into()))??;

    progress("Téléchargement des ressources…".into());
    let index = cancellable(&cancel, fetch_asset_index(&vanilla.asset_index, &paths.assets)).await?;
    let resources = crate::test_hooks::hooks().resources_url();
    // `download_assets_with` lit le drapeau entre les objets ; les requêtes en vol sont abandonnées avec lui.
    let opts = DownloadOptions { cancel: cancel.clone(), ..DownloadOptions::default() };
    cancellable(&cancel, download_assets_with(&index, &paths.assets, resources.as_deref(), |_| {}, &opts)).await?;

    Ok(Prepared {
        java,
        version,
        libs_dir: paths.libraries.clone(),
        assets_dir: paths.assets.clone(),
        natives_dir,
        client_jar,
    })
}
