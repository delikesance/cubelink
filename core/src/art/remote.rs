//! Illustrations d'un projet en ligne : lecture Modrinth et CurseForge.

use super::*;

/// Métadonnées distantes, avant téléchargement des images.
pub(super) struct Remote {
    pub(super) title: String,
    pub(super) author: String,
    pub(super) summary: String,
    pub(super) color: Option<String>,
    pub(super) icon_url: Option<String>,
    /// Chaque capture, dans l'ordre d'affichage : l'URL à télécharger d'abord et, au besoin, un repli (version réduite
    /// de Modrinth, environ 350 px : trop petite pour la visionneuse et la bannière, d'où le plein format d'abord).
    pub(super) shot_urls: Vec<(String, Option<String>)>,
    pub(super) page_url: Option<String>,
}

pub(super) fn hex_color(c: u64) -> String {
    format!("#{:06x}", c & 0xFF_FFFF)
}

pub(super) async fn remote_modrinth(p: &Providers, id: &str) -> Result<Remote> {
    let proj = p.modrinth.project(id).await?;
    // Auteur : le propriétaire de l'équipe, sinon le premier membre ; au pire vide.
    let author = match p.modrinth.project_members(id).await {
        Ok(m) => m
            .iter()
            .find(|m| m.role.eq_ignore_ascii_case("owner"))
            .or_else(|| m.first())
            .map(|m| m.user.username.clone())
            .unwrap_or_default(),
        Err(e) => {
            tracing::warn!("art : équipe Modrinth indisponible : {e}");
            String::new()
        }
    };
    let mut gallery = proj.gallery.clone();
    // Captures « featured » d'abord, puis par `ordering` croissant (ordre d'origine conservé à égalité).
    gallery.sort_by_key(|g| (!g.featured, g.ordering.unwrap_or(i64::MAX)));
    let slug = if proj.slug.is_empty() { id.to_string() } else { proj.slug.clone() };
    Ok(Remote {
        title: proj.title,
        author,
        summary: proj.description,
        color: proj.color.map(hex_color),
        icon_url: proj.icon_url.filter(|u| !u.is_empty()),
        shot_urls: gallery
            .into_iter()
            .filter_map(|g| match g.raw_url.filter(|r| !r.is_empty() && *r != g.url) {
                Some(raw) => Some((raw, Some(g.url).filter(|u| !u.is_empty()))),
                None => Some(g.url).filter(|u| !u.is_empty()).map(|u| (u, None)),
            })
            .collect(),
        page_url: Some(format!("https://modrinth.com/modpack/{slug}")),
    })
}

pub(super) async fn remote_curseforge(p: &Providers, id: &str) -> Result<Remote> {
    let n: u64 = id.trim().parse().map_err(|_| invalid("identifiant CurseForge invalide"))?;
    let m = p.cf.mod_info(n).await?;
    Ok(Remote {
        title: m.name,
        author: m.authors.into_iter().next().map(|a| a.name).unwrap_or_default(),
        summary: m.summary,
        color: None,
        icon_url: m.logo.and_then(|l| l.url.filter(|u| !u.is_empty()).or(l.thumbnail_url)).filter(|u| !u.is_empty()),
        shot_urls: m.screenshots.into_iter().map(|s| s.url).filter(|u| !u.is_empty()).map(|u| (u, None)).collect(),
        page_url: m.links.and_then(|l| l.website_url).filter(|u| u.starts_with("https://")),
    })
}
