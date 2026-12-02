//! Détection du type de pack, import CurseForge et import de zip simple.

use super::*;
use crate::instance::InstanceStore;
use crate::providers::curseforge::CfResolver;
use crate::store::index::StoreIndex;
use crate::types::{Instance, LoaderSpec, Result};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use zip::ZipArchive;

/// Format d'une archive de modpack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackKind {
    Modrinth,
    CurseForge,
    Plain,
}

/// Cible choisie par l'utilisateur pour un zip sans métadonnées (dossier d'instance brut).
#[derive(Debug, Clone)]
pub struct PlainSpec {
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
}

/// Détecte le format de l'archive.
pub fn detect(zip_path: &Path) -> Result<PackKind> {
    let mut archive = open_zip(zip_path)?;
    if archive.by_name(INDEX_NAME).is_ok() {
        return Ok(PackKind::Modrinth);
    }
    if crate::cf_pack::read_cf_manifest(&mut archive).is_some() {
        return Ok(PackKind::CurseForge);
    }
    Ok(PackKind::Plain)
}

/// Résultat d'un import CurseForge : l'instance et les mods qu'on n'a pas pu récupérer.
#[derive(Debug, Clone)]
pub struct CfImportResult {
    pub instance: Instance,
    /// Descriptions lisibles des mods manquants (nom de fichier, ou `projet X / fichier Y`).
    pub missing: Vec<String>,
}

/// Importe un zip CurseForge SANS clé API. Les `.jar` déjà dans les overrides ne sont pas
/// retéléchargés ; les autres sont résolus via l'endpoint web (redirection vers le CDN) puis
/// téléchargés sans hash de référence. Un mod introuvable n'échoue pas l'import : il est listé
/// dans `missing`.
#[allow(clippy::too_many_arguments)]
pub async fn import_curseforge(
    zip_path: &Path,
    cf: &CfResolver,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<CfImportResult> {
    let mut archive = open_zip(zip_path)?;
    let pack = crate::cf_pack::read(&mut archive, cf, opts, &cancel).await?;
    let mut missing = pack.missing;
    let (instance, dl_missing) =
        import_pack(pack.index, archive, &pack.layout, instances, store_root, index, &pack.opts, progress, cancel)
            .await?;
    missing.extend(dl_missing);
    Ok(CfImportResult { instance, missing })
}

/// Dossier racine du contenu d'un zip générique, avec `/` final (vide si le contenu est à la racine).
/// Retire un unique dossier englobant (sauf `mods/`, `config/`...) puis `.minecraft/` ou `minecraft/`.
pub(super) fn plain_root(archive: &mut ZipArchive<File>) -> String {
    let mut names = Vec::new();
    for i in 0..archive.len() {
        if let Ok(n) = archive.by_index_raw(i).and_then(|e| e.name().map(|n| n.into_owned())) {
            if !n.is_empty() && !n.starts_with("__MACOSX/") {
                names.push(n);
            }
        }
    }
    let mut first: Option<&str> = None;
    let mut single = true;
    for n in &names {
        match n.split_once('/') {
            None => {
                single = false;
                break;
            }
            Some((seg, _)) => match first {
                None => first = Some(seg),
                Some(f) if f == seg => {}
                Some(_) => {
                    single = false;
                    break;
                }
            },
        }
    }
    let mut root = String::new();
    if let (true, Some(f)) = (single, first) {
        if !FILE_DIRS.contains(&f) {
            root = format!("{f}/");
        }
    }
    for sub in [".minecraft/", "minecraft/"] {
        let candidate = format!("{root}{sub}");
        if names.iter().any(|n| n.starts_with(&candidate)) {
            root = candidate;
            break;
        }
    }
    root
}

/// Importe un zip sans métadonnées : son contenu est extrait tel quel dans l'instance.
pub async fn import_plain(
    zip_path: &Path,
    spec: &PlainSpec,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    opts: &ImportOptions,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    let mut archive = open_zip(zip_path)?;
    let root = plain_root(&mut archive);
    let pack = MrpackIndex {
        name: spec.name.clone(),
        version_id: String::new(),
        minecraft: spec.minecraft.clone(),
        loader: spec.loader.clone(),
        files: Vec::new(),
    };
    let layout = Layout { common: root, client: None };
    import_pack(pack, archive, &layout, instances, store_root, index, opts, None, cancel).await.map(|(i, _)| i)
}
