//! Récupération des illustrations dans un dossier de préparation.

use super::download::download_image;
use super::remote::{remote_curseforge, remote_modrinth};
use super::*;

/// Récupère l'art d'un projet et écrit les images dans `stage` (dossier vide, créé par l'appelant), sans dépasser
/// `deadline`. Seul l'échec des métadonnées (y compris leur dépassement) est une erreur : une image refusée,
/// inaccessible ou trop lente est ignorée, et à l'échéance on garde ce qui est déjà arrivé.
pub async fn fetch_art(
    p: &Providers,
    source: BrowseSource,
    project_id: &str,
    stage: &Path,
    deadline: Instant,
) -> Result<InstanceArt> {
    let meta = async {
        match source {
            BrowseSource::Modrinth => remote_modrinth(p, project_id).await,
            BrowseSource::Curseforge => remote_curseforge(p, project_id).await,
        }
    };
    let r =
        timeout_at(deadline, meta).await.map_err(|_| Error::Network("délai dépassé pour les métadonnées".into()))??;
    // L'icône d'abord : c'est l'image la plus utile, elle ne doit pas attendre les captures.
    let icon = match &r.icon_url {
        Some(u) => match timeout_at(deadline, download_image(u, p.allow_loopback, stage, "icon")).await {
            Ok(Ok(n)) => Some(n),
            Ok(Err(e)) => {
                tracing::warn!("art : icône ignorée : {e}");
                None
            }
            Err(_) => {
                tracing::warn!("art : icône ignorée : délai dépassé");
                None
            }
        },
        None => None,
    };
    let screenshots = download_screenshots(&r.shot_urls, p.allow_loopback, stage, deadline).await;
    Ok(InstanceArt {
        source: source.as_str().to_string(),
        project_id: project_id.to_string(),
        title: r.title,
        author: r.author,
        summary: r.summary,
        color: r.color,
        icon,
        screenshots,
        page_url: r.page_url,
    })
}

/// Télécharge les captures (`SHOT_PARALLELISM` à la fois, on s'arrête à `MAX_SCREENSHOTS` réussies) et renvoie les
/// noms de fichiers dans l'ordre d'affichage, numérotés sans trou (`shot-1`, `shot-2`…). Une capture introuvable
/// est remplacée par la suivante de la galerie (au plus `2 * MAX_SCREENSHOTS` tentatives). À l'échéance, les
/// téléchargements en cours sont abandonnés et seules les captures complètes sont gardées.
pub(super) async fn download_screenshots(
    urls: &[(String, Option<String>)],
    allow_loopback: bool,
    stage: &Path,
    deadline: Instant,
) -> Vec<String> {
    // Le nom (`shot-<rang>`) est fixé d'avance : pas de collision entre téléchargements parallèles.
    let mut stream = futures_util::stream::iter(urls.iter().take(2 * MAX_SCREENSHOTS).cloned().enumerate())
        // URL possédées : un `&String` dans le future le rendait non `Send` pour le compilateur (commande Tauri async).
        .map(|(i, (url, fallback))| async move {
            let stem = format!("shot-{}", i + 1);
            let mut res = download_image(&url, allow_loopback, stage, &stem).await;
            if let (Err(e), Some(small)) = (&res, fallback) {
                tracing::debug!("art : original refusé ({e}), repli sur la version réduite");
                res = download_image(&small, allow_loopback, stage, &stem).await;
            }
            (i, res)
        })
        .buffer_unordered(SHOT_PARALLELISM);
    let mut got: Vec<(usize, String)> = Vec::new();
    let mut take = |(i, res): (usize, Result<String>)| {
        match res {
            Ok(n) => got.push((i, n)),
            Err(e) => tracing::warn!("art : capture ignorée : {e}"),
        }
        got.len()
    };
    loop {
        match timeout_at(deadline, stream.next()).await {
            Ok(Some(item)) => {
                if take(item) >= MAX_SCREENSHOTS {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => {
                tracing::warn!("art : délai dépassé, captures restantes abandonnées");
                // Ce qui est déjà terminé mais pas encore récupéré est gardé.
                while let Some(Some(item)) = stream.next().now_or_never() {
                    take(item);
                }
                break;
            }
        }
    }
    drop(stream); // abandonne les téléchargements en cours (l'écriture sur disque n'a lieu qu'une fois l'image reçue en entier)
    got.sort_by_key(|(i, _)| *i);
    // Au plus `MAX_SCREENSHOTS` : les images arrivées en plus (téléchargements parallèles) sont supprimées.
    for (_, name) in got.split_off(got.len().min(MAX_SCREENSHOTS)) {
        let _ = std::fs::remove_file(stage.join(name));
    }
    // Pas de trous dans la numérotation : on renomme vers le rang réel.
    let mut names = Vec::with_capacity(got.len());
    for (rank, (i, name)) in got.into_iter().enumerate() {
        if i == rank {
            names.push(name);
            continue;
        }
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        let new_name = format!("shot-{}.{ext}", rank + 1);
        match std::fs::rename(stage.join(&name), stage.join(&new_name)) {
            Ok(()) => names.push(new_name),
            Err(e) => {
                tracing::warn!("art : capture {name} non renumérotée : {e}");
                let _ = std::fs::remove_file(stage.join(&name));
            }
        }
    }
    names
}
