//! Recherche du modpack en ligne le plus proche d'un nom donné.

use super::stage::apply_art;
use super::*;

/// Nom normalisé : alphanumériques en minuscules.
pub(super) fn normalize(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Meilleure correspondance : nom normalisé identique, sinon premier titre (ordre de pertinence) qui COMMENCE par le nom,
/// sinon titre contenant le nom, sinon nom contenant le titre (≥ 3 caractères).
/// `exact` : seulement un nom normalisé identique (recherche automatique, sans demande de l'utilisateur).
pub(super) fn pick_best(name: &str, candidates: &[(String, String)], exact: bool) -> Option<String> {
    let n = normalize(name);
    if n.chars().count() < 3 {
        return None;
    }
    let norm: Vec<(String, &String)> = candidates.iter().map(|(t, id)| (normalize(t), id)).collect();
    if let Some((_, id)) = norm.iter().find(|(t, _)| *t == n) {
        return Some((*id).clone());
    }
    if exact {
        return None;
    }
    if let Some((_, id)) = norm.iter().find(|(t, _)| t.starts_with(&n)) {
        return Some((*id).clone());
    }
    if let Some((_, id)) = norm.iter().find(|(t, _)| t.contains(&n)) {
        return Some((*id).clone());
    }
    norm.iter().find(|(t, _)| t.chars().count() >= 3 && n.contains(t.as_str())).map(|(_, id)| (*id).clone())
}

/// Cherche un modpack par nom (Modrinth, puis CurseForge) : `(source, id du projet)`.
pub async fn lookup_modpack(p: &Providers, name: &str, exact: bool) -> Result<(BrowseSource, String)> {
    let mut first_err: Option<Error> = None;
    let f = SearchFilters { project_type: Some("modpack".into()), limit: Some(20), ..Default::default() };
    match p.modrinth.search(name, &f).await {
        Ok(r) => {
            let c: Vec<_> = r.hits.into_iter().map(|h| (h.title, h.project_id)).collect();
            if let Some(id) = pick_best(name, &c, exact) {
                return Ok((BrowseSource::Modrinth, id));
            }
        }
        Err(e) => first_err = Some(e),
    }
    if p.cf.has_key() {
        match p.cf.search(cfapi::CLASS_MODPACK, name, None, None, cfapi::sort_field(None), 0, 20).await {
            Ok(r) => {
                let c: Vec<_> = r.data.into_iter().map(|m| (m.name, m.id.to_string())).collect();
                if let Some(id) = pick_best(name, &c, exact) {
                    return Ok((BrowseSource::Curseforge, id));
                }
            }
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Err(Error::NotFound(format!(
            "Aucun modpack correspondant à « {name} » trouvé. Choisis une image à la main."
        ))),
    }
}

/// Récupération de l'art du projet d'origine du modpack s'il est connu (`Instance::pack`), sinon recherche par le
/// nom de l'instance. `auto` (sans demande de l'utilisateur) : jamais
/// pour une instance créée à la main, et seulement sur un nom identique (« Test » ne doit pas devenir « Testro's… »).
pub async fn lookup_and_apply(p: &Providers, store: &InstanceStore, instance_id: &str, auto: bool) -> Result<Instance> {
    let inst = store.get(instance_id)?;
    if auto && store.is_custom(instance_id) {
        return Err(Error::NotFound("instance créée à la main : pas d'illustration automatique".into()));
    }
    // Origine connue (installée depuis Parcourir, ou reconnue par empreinte) : le projet exact, sans recherche
    // par nom, qui pourrait désigner un homonyme. Un échec réseau n'y change rien : pas de repli par nom.
    if let Some(pack) = &inst.pack {
        if let Ok(source) = BrowseSource::parse(&pack.source) {
            return apply_art(p, store, instance_id, source, &pack.project_id).await;
        }
    }
    let (source, id) = lookup_modpack(p, &inst.name, auto).await?;
    apply_art(p, store, instance_id, source, &id).await
}

// ---------- Lecture et choix manuel ----------
