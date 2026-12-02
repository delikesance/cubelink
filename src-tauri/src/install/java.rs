//! Choix et installation de Java pour une instance.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::java::{check_configured, default_search_dirs, find_installed, select_for, ConfiguredJava};
use core_lib::java_install;
use core_lib::types::{Error, Result};

use super::download::cancellable;
use crate::state::Paths;

/// Un chemin de Java choisi à la main, avec son origine : elle décide de ce qui se passe s'il ne convient pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaSetting {
    /// Réglage propre à l'instance : imposé, un Java qui ne convient pas fait échouer le lancement (message explicite).
    Instance(String),
    /// Réglage global (Paramètres) : simple candidat, ignoré (et journalisé) s'il ne convient pas à cette version.
    Global(String),
}

impl JavaSetting {
    /// Le réglage propre à l'instance s'il est renseigné, sinon le global.
    pub fn for_instance(instance: Option<&str>, global: Option<String>) -> Option<JavaSetting> {
        let own = instance.map(str::trim).filter(|j| !j.is_empty());
        match (own, global.filter(|g| !g.trim().is_empty())) {
            (Some(i), _) => Some(JavaSetting::Instance(i.to_string())),
            (None, Some(g)) => Some(JavaSetting::Global(g)),
            (None, None) => None,
        }
    }

    /// Réglage global seul (création, import, rejoindre un ami : l'instance n'a pas encore de Java propre).
    pub fn global(global: Option<String>) -> Option<JavaSetting> {
        Self::for_instance(None, global)
    }
}

/// Évalue le Java réglé à la main. `Ok(Some)` : à utiliser. `Ok(None)` : réglage global qui ne convient pas, à ignorer.
/// `Err` : réglage d'instance qui ne convient pas. Un Java dont la version ne se lit pas (wrapper, sortie inhabituelle)
/// est gardé tel quel, comme avant : on ne peut pas affirmer qu'il est faux.
pub(super) async fn resolve_setting(setting: &JavaSetting, required: u32, mc: &str) -> Result<Option<PathBuf>> {
    let (own, raw) = match setting {
        JavaSetting::Instance(p) => (true, p),
        JavaSetting::Global(p) => (false, p),
    };
    let p = PathBuf::from(raw);
    if !p.is_file() {
        if own {
            return Err(Error::NotFound("l'exécutable Java configuré est introuvable".into()));
        }
        eprintln!("[java] Java des Paramètres introuvable, ignoré : Cubelink choisit le Java de Minecraft {mc} (Java {required})");
        return Ok(None);
    }
    let probe_path = p.clone();
    let verdict = tokio::task::spawn_blocking(move || check_configured(&probe_path, required))
        .await
        .map_err(|_| Error::Other("vérification de Java interrompue".into()))?;
    match (verdict, own) {
        (ConfiguredJava::Fits | ConfiguredJava::Unprobeable, _) => Ok(Some(p)),
        // Java d'instance plus récent que le minimum d'un vieux Minecraft (11 ou 17 pour un 1.16.5 : Java 8) : choix explicite
        // du joueur, qui fonctionne en vanilla et avec Fabric. On le garde (comme avant) au lieu de faire échouer le lancement.
        (ConfiguredJava::Mismatch { found }, true) if required < 16 && found > required => {
            eprintln!("[java] Java {found} réglé pour l'instance, Minecraft {mc} demande Java {required} : gardé, choix explicite");
            Ok(Some(p))
        }
        (ConfiguredJava::Mismatch { found }, true) => Err(Error::Invalid(format!(
            "Java {found} configuré pour cette instance, Minecraft {mc} demande Java {required}. Change le chemin ou vide-le pour laisser Cubelink choisir."
        ))),
        (ConfiguredJava::Mismatch { found }, false) => {
            eprintln!("[java] Java {found} des Paramètres ignoré : Minecraft {mc} demande Java {required}, Cubelink choisit le bon");
            Ok(None)
        }
    }
}

pub(super) async fn resolve_java(
    paths: &Paths,
    required: u32,
    mc: &str,
    setting: Option<&JavaSetting>,
    cancel: &Arc<AtomicBool>,
) -> Result<PathBuf> {
    // Mode test : chemin de java imposé (faux java), pris tel quel, jamais sondé.
    if let Some(p) = crate::test_hooks::hooks().java_path.as_ref() {
        return if p.is_file() {
            Ok(p.clone())
        } else {
            Err(Error::NotFound("l'exécutable Java configuré est introuvable".into()))
        };
    }
    if let Some(s) = setting {
        if let Some(p) = resolve_setting(s, required, mc).await? {
            return Ok(p);
        }
    }
    let dirs = default_search_dirs(&paths.java);
    let installs = tokio::task::spawn_blocking(move || find_installed(&dirs))
        .await
        .map_err(|_| Error::Other("recherche de Java interrompue".into()))?;
    if let Some(i) = select_for(required, &installs) {
        return Ok(i.path.clone());
    }
    let (os, arch) = (java_install::host_os(), java_install::host_arch());
    let pkg = cancellable(cancel, async {
        match &crate::test_hooks::hooks().adoptium {
            Some(u) => java_install::resolve_package_from(u, required, os, arch).await,
            None => java_install::resolve_package(required, os, arch).await,
        }
    })
    .await?;
    // `install` lit le drapeau pendant le téléchargement et avant l'extraction.
    let cancel = cancel.clone();
    let done = if crate::test_hooks::hooks().skip_java_probe {
        let probe = Arc::new(crate::test_hooks::FakeProbe(pkg.major));
        java_install::install_with(&pkg, &paths.java, |_, _| {}, cancel, probe).await?
    } else {
        java_install::install(&pkg, &paths.java, |_, _| {}, cancel).await?
    };
    Ok(done.java_exe)
}
