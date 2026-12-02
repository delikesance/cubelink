//! Type d'installation, paquet téléchargé en cache et messages associés.

use std::path::{Path, PathBuf};

/// Page de la dernière release (bouton « Voir la release » côté front).
pub(super) const RELEASE_URL: &str = "https://github.com/delikesance/cubelink/releases/latest";

/// Où et comment le launcher est installé : décide si l'updater peut remplacer le binaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Windows (MSI) ou autre : comportement historique de l'updater.
    Standard,
    /// Paquet MSIX du Microsoft Store : le Store gère les mises à jour.
    Store,
    /// AppImage inscriptible : l'updater remplace `$APPIMAGE`.
    AppImage,
    /// Linux géré ailleurs : on vérifie la version mais on n'installe pas.
    Packaged(Packager),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packager {
    Nix,
    Autre,
}

/// Pure : `linux` (cible), `appimage` (variable `APPIMAGE`), chemin de l'exécutable, `writable` (l'AppImage peut être remplacée).
pub fn install_kind(linux: bool, appimage: Option<&str>, exe_path: &str, writable: bool) -> InstallKind {
    if exe_path.to_lowercase().contains("\\windowsapps\\") {
        return InstallKind::Store;
    }
    if !linux {
        return InstallKind::Standard;
    }
    if exe_path.starts_with("/nix/store/") || appimage.is_some_and(|a| a.starts_with("/nix/store/")) {
        return InstallKind::Packaged(Packager::Nix);
    }
    match appimage {
        Some(a) if !a.is_empty() && writable => InstallKind::AppImage,
        _ => InstallKind::Packaged(Packager::Autre),
    }
}

/// Message affiché pour un paquet qu'on ne met pas à jour nous-mêmes.
pub(super) fn packaged_message(p: Packager) -> String {
    match p {
        Packager::Nix => "Cubelink est installé via Nix : mets à jour ton paquet ou ton flake pour passer à cette version.".into(),
        // Le .rpm n'est qu'un asset de la release GitHub (aucun dépôt dnf) : `dnf upgrade` ne le trouverait pas.
        Packager::Autre => "Cubelink n'est pas une AppImage modifiable : télécharge la nouvelle version (le .rpm ou l'AppImage) depuis la page de la release.".into(),
    }
}

/// Message quand `update.install` échoue (sous Linux, lien explicite vers la release).
pub(super) fn install_failed_message(linux: bool) -> String {
    if linux {
        format!("L'installation a échoué (l'AppImage est peut-être en lecture seule). Télécharge la nouvelle version : {RELEASE_URL}")
    } else {
        "L'installation de la mise à jour a échoué. Réessaie, ou télécharge la dernière version depuis GitHub.".into()
    }
}

/// `$APPIMAGE` peut-il être remplacé ? L'updater la renomme puis écrit la nouvelle à sa place : seul le dossier doit
/// accepter l'écriture. On n'ouvre jamais l'AppImage elle-même : elle tourne, et Linux refuse de l'ouvrir en écriture
/// (ETXTBSY), ce qui la faisait passer à tort pour un paquet en lecture seule.
pub(super) fn appimage_writable(appimage: &str) -> bool {
    let p = std::path::Path::new(appimage);
    let (Some(dir), true) = (p.parent(), p.is_file()) else { return false };
    let probe = dir.join(format!(".cubelink-probe-{}", std::process::id()));
    let created = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    if created {
        let _ = std::fs::remove_file(&probe);
    }
    created
}

/// Nom (sans dossier) du paquet en cache pour `version` : seuls les caractères sûrs sont gardés.
pub(super) fn package_name(version: &str, ext: &str) -> String {
    let v: String = version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+') { c } else { '_' })
        .collect();
    format!("cubelink-{v}.{ext}")
}

/// Pure (E/S disque) : écrit `bytes` dans `dir/cubelink-<version>.pkg` (fichier `.part` puis renommage, donc jamais de
/// paquet tronqué). Crée le dossier au besoin.
pub(super) fn store_package(dir: &Path, version: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let (part, pkg) = (dir.join(package_name(version, "part")), dir.join(package_name(version, "pkg")));
    let res = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &pkg));
    if res.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    res.map(|()| pkg)
}

/// Supprime les paquets (`cubelink-*.pkg` / `.part`) de `dir`, sauf `keep`. Les autres fichiers ne sont pas touchés.
pub(super) fn purge_cache(dir: &Path, keep: Option<&Path>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.starts_with("cubelink-") && (name.ends_with(".pkg") || name.ends_with(".part"));
        if ours && keep != Some(path.as_path()) {
            let _ = std::fs::remove_file(&path);
        }
    }
}
