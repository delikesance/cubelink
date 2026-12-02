//! Téléchargement d'un modpack et résolution de son origine.

use super::*;
use crate::providers::modrinth_dl::DlOptions;
use crate::store::index::StoreIndex;
use crate::types::{PackOrigin, Result};
use std::path::{Path, PathBuf};

/// Télécharge le fichier d'un modpack (`.mrpack` Modrinth, zip CurseForge) et le copie sous `tmp_dir`
/// avec son nom d'origine. L'appelant lance ensuite l'import. Renvoie le chemin du fichier copié.
pub async fn fetch_modpack(
    p: &Providers,
    input: &BrowseInstallInput,
    store_root: &Path,
    index: &StoreIndex,
    tmp_dir: &Path,
    dl: &DlOptions,
    progress: ProgressCb<'_>,
) -> Result<(PathBuf, PackOrigin)> {
    if input.kind != BrowseKind::Modpack {
        return Err(invalid("ce n'est pas un modpack"));
    }
    let ext = match input.source {
        BrowseSource::Modrinth => ".mrpack",
        BrowseSource::Curseforge => ".zip",
    };
    let (pl, _) = plan_main(p, input, None, None, ext).await?;
    progress(0, 1, &pl.name);
    let obj = fetch(&pl, store_root, index, dl).await?;
    std::fs::create_dir_all(tmp_dir)?;
    let dest = tmp_dir.join(&pl.name);
    std::fs::copy(store_root.join(&obj.rel_path), &dest)?;
    progress(1, 1, &pl.name);
    // Projet et version réellement téléchargés (la plus récente compatible quand `version_id` est absent).
    let origin = PackOrigin {
        source: pl.source.as_str().to_string(),
        project_id: pl.project_id.clone(),
        version_id: pl.version_id.clone(),
    };
    Ok((dest, origin))
}

/// Durée maximale de la recherche d'un `.mrpack` local dans le catalogue.
pub(super) const PACK_LOOKUP_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Retrouve le projet et la version Modrinth d'un `.mrpack` local par son SHA-1 (`/version_file/{sha1}`).
/// Meilleur effort : `None` si Modrinth ne connaît pas le fichier (pack modifié ou non publié), hors ligne ou
/// trop lent. Ne renvoie jamais d'erreur, l'import ne doit pas en dépendre.
pub async fn resolve_pack_origin(p: &Providers, file: &Path) -> Option<PackOrigin> {
    let path = file.to_path_buf();
    let sha1 = match tokio::task::spawn_blocking(move || crate::unknown_mods::sha1_file(&path)).await {
        Ok(Ok(h)) => h,
        _ => return None,
    };
    match tokio::time::timeout(PACK_LOOKUP_BUDGET, p.modrinth.version_from_hash(&sha1)).await {
        Ok(Ok(Some(v))) => Some(PackOrigin {
            source: BrowseSource::Modrinth.as_str().to_string(),
            project_id: v.project_id,
            version_id: v.id,
        }),
        Ok(Ok(None)) => None,
        Ok(Err(e)) => {
            tracing::warn!("origine du modpack : recherche par empreinte impossible : {e}");
            None
        }
        Err(_) => {
            tracing::warn!("origine du modpack : délai dépassé");
            None
        }
    }
}
