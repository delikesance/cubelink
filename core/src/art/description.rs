//! Description d'un modpack : récupération, nettoyage et cache.

use super::download::write_atomic;
use super::*;

/// Cache de la description longue, dans `art/` (supprimé avec les illustrations).
/// Le suffixe change quand le nettoyage change, pour ne pas resservir un ancien cache.
pub(super) const DESCRIPTION_FILE: &str = "description-v3.html";
/// Au-delà, la description en cache est redemandée (en cas d'échec réseau, l'ancienne reste servie).
pub(super) const DESCRIPTION_TTL: Duration = Duration::from_secs(24 * 3600);
pub(super) const MAX_DESCRIPTION_BYTES: usize = 512 * 1024;

/// Nettoie du HTML venu d'un hébergeur : balises de mise en forme, liens et images en http(s) seulement ;
/// pas de script, de style, d'iframe ni d'attribut d'événement. Les liens s'ouvrent dans le navigateur.
pub fn sanitize_description(html: &str) -> String {
    let clean = ammonia::Builder::default()
        .url_schemes(["http", "https"].into_iter().collect())
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        // Centrage d'origine (boutons, bannières) : seul `text-align` survit dans `style`.
        .add_generic_attributes(["style", "align"])
        .filter_style_properties(["text-align"].into_iter().collect())
        .clean(html)
        .to_string();
    drop_empty_blocks(&clean)
}

/// Retire les blocs vides servant d'espacement (`<p>&nbsp;</p>`, `<h2><br></h2>`…), qui creusent des trous.
pub(super) fn drop_empty_blocks(html: &str) -> String {
    let mut out = html.replace(r#" style="""#, "");
    // Plusieurs passes : vider un `<span>` peut laisser son `<h2>` parent vide.
    loop {
        let before = out.len();
        for tag in ["span", "strong", "em", "b", "i", "p", "h1", "h2", "h3", "h4", "h5", "h6", "div"] {
            for inner in ["", "&nbsp;", "<br>", " ", "&nbsp;<br>", "<br>&nbsp;"] {
                out = out.replace(&format!("<{tag}>{inner}</{tag}>"), "");
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Markdown (Modrinth, HTML intégré accepté) vers HTML, avant nettoyage.
pub(super) fn markdown_to_html(md: &str) -> String {
    use pulldown_cmark::{Options, Parser};
    let mut out = String::new();
    pulldown_cmark::html::push_html(
        &mut out,
        Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH),
    );
    out
}

/// Description longue d'un projet, en HTML nettoyé.
pub async fn fetch_description(p: &Providers, source: BrowseSource, project_id: &str) -> Result<String> {
    let raw = match source {
        BrowseSource::Modrinth => markdown_to_html(&p.modrinth.project(project_id).await?.body),
        BrowseSource::Curseforge => {
            let n: u64 = project_id.trim().parse().map_err(|_| invalid("identifiant CurseForge invalide"))?;
            p.cf.mod_description(n).await?
        }
    };
    let mut html = sanitize_description(&raw);
    if html.len() > MAX_DESCRIPTION_BYTES {
        let mut cut = MAX_DESCRIPTION_BYTES;
        while !html.is_char_boundary(cut) {
            cut -= 1;
        }
        html = sanitize_description(&html[..cut]);
    }
    Ok(html)
}

/// Description longue de l'instance (HTML nettoyé), depuis le cache de `art/` ou l'hébergeur d'origine.
/// `None` pour une instance sans projet d'origine (illustration « custom » ou absente).
pub async fn instance_description(p: &Providers, store: &InstanceStore, instance_id: &str) -> Result<Option<String>> {
    let inst = store.get(instance_id)?;
    let Some(art) = inst.art else { return Ok(None) };
    let source = match art.source.as_str() {
        "modrinth" => BrowseSource::Modrinth,
        "curseforge" => BrowseSource::Curseforge,
        _ => return Ok(None),
    };
    let dir = store.art_dir(instance_id)?;
    let path = dir.join(DESCRIPTION_FILE);
    let cached = std::fs::read_to_string(&path).ok();
    let fresh = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < DESCRIPTION_TTL);
    if let (Some(c), true) = (&cached, fresh) {
        return Ok(Some(c.clone()));
    }
    match fetch_description(p, source, &art.project_id).await {
        Ok(html) => {
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = write_atomic(&dir, DESCRIPTION_FILE, html.as_bytes());
            }
            Ok(Some(html))
        }
        Err(e) => match cached {
            Some(c) => {
                tracing::warn!("description : hébergeur indisponible, cache servi : {e}");
                Ok(Some(c))
            }
            None => Err(e),
        },
    }
}
