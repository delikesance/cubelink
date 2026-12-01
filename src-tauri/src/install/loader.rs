//! Installation du loader (Fabric, Quilt, NeoForge, Forge) et des bibliothèques.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use core_lib::launch_args::LaunchVersion;
use core_lib::loader::fabric::FabricClient;
use core_lib::loader::{fabric, forge, neoforge, quilt};
use core_lib::mojang::libraries::Library;
use core_lib::mojang::versions::VersionJson;
use core_lib::types::{Error, Loader, LoaderSpec, Result};

use super::download::{cancellable, check_cancel, download_verified, valid_on_disk, write_atomic};
use super::safe_rel;
use crate::state::Paths;

fn fabric_client() -> FabricClient {
    match &crate::test_hooks::hooks().fabric_meta {
        Some(u) => FabricClient::with_meta_url(u.clone()),
        None => FabricClient::new(),
    }
}

fn quilt_client() -> quilt::QuiltClient {
    match &crate::test_hooks::hooks().quilt_meta {
        Some(u) => quilt::QuiltClient::with_meta_url(u.clone()),
        None => quilt::QuiltClient::new(),
    }
}

fn neoforge_client() -> neoforge::NeoForgeClient {
    match &crate::test_hooks::hooks().neoforge_maven {
        Some(u) => neoforge::NeoForgeClient::with_maven_url(u.clone()),
        None => neoforge::NeoForgeClient::new(),
    }
}

/// Forge : le Maven et les « promotions » ; si seul le Maven est surchargé, il sert aux deux.
fn forge_client() -> forge::ForgeClient {
    let h = crate::test_hooks::hooks();
    match (&h.forge_maven, &h.forge_files) {
        (None, None) => forge::ForgeClient::new(),
        (m, f) => {
            let maven = m.clone().unwrap_or_else(|| forge::DEFAULT_MAVEN_URL.to_string());
            let files = f.clone().or_else(|| m.clone()).unwrap_or_else(|| forge::DEFAULT_FILES_URL.to_string());
            forge::ForgeClient::with_urls(maven, files)
        }
    }
}

pub fn loader_key(mc: &str, spec: &LoaderSpec) -> String {
    let name = match spec.loader {
        Loader::Vanilla => "vanilla",
        Loader::Fabric => "fabric",
        Loader::Quilt => "quilt",
        Loader::NeoForge => "neoforge",
        Loader::Forge => "forge",
    };
    format!("{name}-{mc}-{}", spec.version)
}

/// Choisit la dernière version stable du loader si `version` est vide.
pub async fn resolve_loader_version(mc: &str, spec: &LoaderSpec) -> Result<String> {
    if !spec.version.is_empty() || spec.loader == Loader::Vanilla {
        return Ok(spec.version.clone());
    }
    match spec.loader {
        Loader::Vanilla => Ok(String::new()),
        Loader::Fabric => fabric::latest_stable(&fabric_client().list_loader_versions(mc).await?)
            .map(|v| v.version.clone())
            .ok_or_else(|| Error::NotFound(format!("aucune version de Fabric pour Minecraft {mc}"))),
        Loader::Quilt => quilt::latest_stable(&quilt_client().list_loader_versions(mc).await?)
            .map(|v| v.version.clone())
            .ok_or_else(|| Error::NotFound(format!("aucune version de Quilt pour Minecraft {mc}"))),
        Loader::NeoForge => neoforge_client().latest_stable(mc).await,
        Loader::Forge => forge_client().recommended(mc).await,
    }
}

pub(super) async fn missing_libs(client: &reqwest::Client, libs: &[Library], libs_dir: &Path) -> Result<()> {
    for lib in libs {
        safe_rel(&lib.path)?;
        let dest = libs_dir.join(&lib.path);
        if valid_on_disk(&dest, lib.size) {
            continue;
        }
        if lib.url.is_empty() {
            // Produite localement par les processeurs du loader.
            continue;
        }
        download_verified(client, &lib.url, &dest, lib.sha1.as_deref(), lib.size).await?;
    }
    Ok(())
}

/// Installe le loader et renvoie la version de lancement fusionnée.
pub(super) async fn install_loader(
    paths: &Paths,
    client_jar: &Path,
    mc: &str,
    spec: &LoaderSpec,
    vanilla: &VersionJson,
    java: &Path,
    cancel: &AtomicBool,
) -> Result<LaunchVersion> {
    let dir = paths.loaders.join(loader_key(mc, spec));
    tokio::fs::create_dir_all(&dir).await?;
    match spec.loader {
        Loader::Vanilla => Ok(LaunchVersion::Vanilla(vanilla.clone())),
        Loader::Fabric | Loader::Quilt => install_fabric_like(paths, &dir, mc, spec, vanilla, cancel).await,
        Loader::NeoForge | Loader::Forge => {
            install_forge_like(paths, &dir, client_jar, mc, spec, vanilla, java, cancel).await
        }
    }
}

/// Fabric et Quilt : un profil JSON puis ses bibliothèques.
async fn install_fabric_like(
    paths: &Paths,
    dir: &Path,
    mc: &str,
    spec: &LoaderSpec,
    vanilla: &VersionJson,
    cancel: &AtomicBool,
) -> Result<LaunchVersion> {
    let versions_dir = dir.join("versions");
    let profile = fabric_like_profile(dir, mc, spec, cancel).await?;
    if spec.loader == Loader::Fabric {
        cancellable(cancel, fabric_client().install(&profile, &paths.libraries, &versions_dir)).await?;
        Ok(LaunchVersion::Merged(fabric::merge_with_vanilla(vanilla, &profile)))
    } else {
        cancellable(cancel, quilt_client().install(&profile, &paths.libraries, &versions_dir)).await?;
        Ok(LaunchVersion::Merged(quilt::merge_with_vanilla(vanilla, &profile)))
    }
}

/// Profil Fabric ou Quilt : relu du disque s'il est déjà là, sinon téléchargé puis écrit.
async fn fabric_like_profile(
    dir: &Path,
    mc: &str,
    spec: &LoaderSpec,
    cancel: &AtomicBool,
) -> Result<serde_json::Value> {
    let profile_file = dir.join("profile.json");
    match tokio::fs::read(&profile_file).await.ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(p) => Ok(p),
        None => {
            let p = if spec.loader == Loader::Fabric {
                cancellable(cancel, fabric_client().fetch_profile(mc, &spec.version)).await?
            } else {
                cancellable(cancel, quilt_client().fetch_profile(mc, &spec.version)).await?
            };
            write_atomic(&profile_file, p.to_string().as_bytes()).await?;
            Ok(p)
        }
    }
}

/// NeoForge et Forge : l'installeur est téléchargé puis ses processeurs tournent une seule fois (marqueur).
#[allow(clippy::too_many_arguments)]
async fn install_forge_like(
    paths: &Paths,
    dir: &Path,
    client_jar: &Path,
    mc: &str,
    spec: &LoaderSpec,
    vanilla: &VersionJson,
    java: &Path,
    cancel: &AtomicBool,
) -> Result<LaunchVersion> {
    let versions_dir = dir.join("versions");
    let installer = dir.join("installer.jar");
    let is_neo = spec.loader == Loader::NeoForge;
    if !valid_on_disk(&installer, None) {
        if is_neo {
            cancellable(cancel, neoforge_client().download_installer(&spec.version, &installer)).await?;
        } else {
            cancellable(cancel, forge_client().download_installer(mc, &spec.version, &installer)).await?;
        }
    }
    let ctx = neoforge::ProcessContext {
        libs_dir: paths.libraries.clone(),
        minecraft_jar: client_jar.to_path_buf(),
        root: paths.root.clone(),
        work_dir: dir.join("work"),
    };
    let marker = dir.join(".installed");
    let merged = if is_neo {
        let profile = neoforge::parse_installer(&installer)?;
        if !marker.exists() {
            cancellable(cancel, neoforge_client().install_libraries(&profile, &paths.libraries)).await?;
            neoforge::write_version_json(&profile, &versions_dir).await?;
            // Les processeurs (Java synchrone) ne s'interrompent pas : on ne les démarre pas si l'annulation est déjà demandée.
            check_cancel(cancel)?;
            run_processors_blocking(installer.clone(), ctx, java.to_path_buf(), true).await?;
            tokio::fs::write(&marker, b"ok").await?;
        }
        neoforge::merge_with_vanilla(vanilla, &profile)
    } else {
        let inst = forge::parse_installer(&installer)?;
        if !marker.exists() {
            match inst.era {
                forge::Era::Legacy => forge::extract_universal(&inst, &paths.libraries)?,
                forge::Era::Modern => {
                    cancellable(cancel, neoforge_client().install_libraries(&inst.profile, &paths.libraries)).await?
                }
            }
            neoforge::write_version_json(&inst.profile, &versions_dir).await?;
            check_cancel(cancel)?;
            run_processors_blocking(installer.clone(), ctx, java.to_path_buf(), false).await?;
            tokio::fs::write(&marker, b"ok").await?;
        }
        forge::merge_with_vanilla(vanilla, &inst)
    };
    Ok(LaunchVersion::Merged(merged))
}

/// Les processeurs lancent des processus Java synchrones : hors du runtime async.
async fn run_processors_blocking(
    installer: PathBuf,
    ctx: neoforge::ProcessContext,
    java: PathBuf,
    is_neo: bool,
) -> Result<()> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        let runner = neoforge::JavaRunner { java };
        if is_neo {
            let p = neoforge::parse_installer(&installer)?;
            neoforge::run_processors(&p, &ctx, &runner)?;
        } else {
            let p = forge::parse_installer(&installer)?;
            if p.era == forge::Era::Modern {
                neoforge::run_processors(&p.profile, &ctx, &runner)?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| Error::Other("installation du loader interrompue".into()))?
}
