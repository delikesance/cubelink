//! Application des illustrations à une instance, dossier de préparation compris.

use super::fetch::fetch_art;
use super::*;

/// Supprime le dossier de préparation à la sortie, quelle qu'elle soit : erreur, panique ou abandon du future
/// (délai de l'appelant, fermeture de l'app). Après un renommage réussi, il n'existe plus : ne fait alors rien.
pub(super) struct StageGuard(PathBuf);

impl Drop for StageGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Supprime les dossiers de préparation (`art.tmp*`) laissés par un arrêt brutal. Les récents sont épargnés : ils
/// appartiennent peut-être à un `apply_art` en cours sur la même instance.
pub(super) fn clean_stale_stages(art_dir: &Path) {
    clean_stages_older_than(art_dir, STALE_STAGE);
}

pub(super) fn clean_stages_older_than(art_dir: &Path, max_age: Duration) {
    let Some(parent) = art_dir.parent() else { return };
    let Ok(rd) = std::fs::read_dir(parent) else { return };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with("art.tmp") {
            continue;
        }
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if stale {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Récupère l'art et remplace entièrement le dossier `art/` de l'instance, puis met à jour `instance.json`.
pub async fn apply_art(
    p: &Providers,
    store: &InstanceStore,
    instance_id: &str,
    source: BrowseSource,
    project_id: &str,
) -> Result<Instance> {
    apply_art_within(p, store, instance_id, source, project_id, FETCH_BUDGET).await
}

pub(super) async fn apply_art_within(
    p: &Providers,
    store: &InstanceStore,
    instance_id: &str,
    source: BrowseSource,
    project_id: &str,
    budget: Duration,
) -> Result<Instance> {
    let deadline = Instant::now() + budget;
    let art_dir = store.art_dir(instance_id)?;
    store.get(instance_id)?;
    clean_stale_stages(&art_dir);
    // Nom unique : deux `apply_art` simultanés sur la même instance ne partagent jamais de dossier.
    let stage = art_dir.with_file_name(format!("art.tmp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&stage)?;
    let _guard = StageGuard(stage.clone());
    let art = fetch_art(p, source, project_id, &stage, deadline).await?;
    let _ = std::fs::remove_dir_all(&art_dir);
    if let Err(e) = std::fs::rename(&stage, &art_dir) {
        // Un `apply_art` concurrent vient de recréer `art/` entre-temps : le dernier arrivé gagne.
        tracing::warn!("art : remplacement de art/ en conflit ({e}), nouvel essai");
        let _ = std::fs::remove_dir_all(&art_dir);
        std::fs::rename(&stage, &art_dir)?;
    }
    store.set_art(instance_id, Some(art))
}

/// Meilleur effort (installation d'un modpack) : ne renvoie jamais d'erreur, journalise l'échec et
/// rend l'instance inchangée. Borné dans le temps par `FETCH_BUDGET` ; au dépassement, l'art déjà reçu est appliqué.
pub async fn try_apply_art(
    p: &Providers,
    store: &InstanceStore,
    instance: Instance,
    source: BrowseSource,
    project_id: &str,
) -> Instance {
    try_apply_art_within(p, store, instance, source, project_id, FETCH_BUDGET).await
}

pub(super) async fn try_apply_art_within(
    p: &Providers,
    store: &InstanceStore,
    instance: Instance,
    source: BrowseSource,
    project_id: &str,
    budget: Duration,
) -> Instance {
    let id = instance.id.clone();
    match apply_art_within(p, store, &id, source, project_id, budget).await {
        Ok(updated) => updated,
        Err(e) => {
            tracing::warn!("art : récupération impossible pour {id} : {e}");
            instance
        }
    }
}
