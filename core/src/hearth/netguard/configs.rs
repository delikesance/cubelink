//! Réécriture des configurations de mods pour les lier à la boucle locale.

use crate::types::Result;
use std::path::Path;

pub(super) const LOOPBACK: &str = "127.0.0.1";

pub(super) fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

pub(super) fn is_comment(trimmed: &str) -> bool {
    trimmed.starts_with(['#', '!']) || trimmed.starts_with("//")
}

/// Joint des lignes avec la fin de ligne du fichier d'origine, plus une fin de ligne finale.
pub(super) fn join_lines(lines: &[String], eol: &str) -> String {
    let mut out = lines.join(eol);
    out.push_str(eol);
    out
}

/// Fichier `.properties` : remplace la valeur de chaque clé de `forced` (la première occurrence, les doublons sont
/// supprimés) et ajoute à la fin celles qui manquent. Les commentaires et les autres clés sont gardés.
pub fn rewrite_properties(existing: &str, forced: &[(&str, String)]) -> String {
    let mut done = vec![false; forced.len()];
    let mut out = String::new();
    for line in existing.lines() {
        let key = line.trim_start().split(['=', ':']).next().unwrap_or("").trim();
        let idx = forced.iter().position(|(k, _)| !is_comment(line.trim_start()) && *k == key);
        match idx {
            Some(i) if !done[i] => {
                done[i] = true;
                out.push_str(&format!("{}={}\n", forced[i].0, forced[i].1));
            }
            // Doublon d'une clé déjà réécrite : supprimé.
            Some(_) => {}
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for (i, (k, v)) in forced.iter().enumerate() {
        if !done[i] {
            out.push_str(&format!("{k}={v}\n"));
        }
    }
    out
}

/// YAML : force la valeur de la clé `path` (clés imbriquées repérées par l'indentation, sans analyseur complet).
/// `create_top_level` : une clé de premier niveau absente est ajoutée à la fin. Une clé imbriquée absente n'est pas
/// créée (le fichier est rendu tel quel). Les commentaires et le reste du fichier sont gardés.
pub fn render_yaml_key(existing: &str, path: &[&str], value: &str, create_top_level: bool) -> String {
    let eol = eol_of(existing);
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    // Pile des clés ouvertes : (indentation, clé).
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut found = false;
    for line in lines.iter_mut() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("- ") || trimmed == "-" {
            continue;
        }
        let indent = line.len() - trimmed.len();
        let Some((raw_key, rest)) = trimmed.split_once(':') else { continue };
        // `clé:` suivi d'une valeur ou de rien ; « http://x » n'est pas une clé (pas d'espace après les deux-points).
        if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
            continue;
        }
        let key = raw_key.trim().trim_matches(['"', '\'']).to_string();
        while stack.last().is_some_and(|(i, _)| *i >= indent) {
            stack.pop();
        }
        let is_target = stack.len() + 1 == path.len()
            && stack.iter().zip(path).all(|((_, k), p)| k == p)
            && key == path[path.len() - 1];
        if is_target {
            *line = format!("{}{}: {}", " ".repeat(indent), raw_key.trim(), value);
            found = true;
        } else if rest.trim().is_empty() || rest.trim().starts_with('#') {
            stack.push((indent, key));
        }
    }
    if !found && create_top_level && path.len() == 1 {
        lines.push(format!("{}: {}", path[0], value));
    }
    join_lines(&lines, eol)
}

/// HOCON (BlueMap) : force `key: "value"` pour chaque ligne active de cette clé à la racine, sinon l'ajoute à la fin
/// (en HOCON la dernière valeur l'emporte). Un document entouré d'accolades n'est pas touché.
pub fn render_hocon_key(existing: &str, key: &str, value: &str) -> String {
    if existing.trim_start().starts_with('{') {
        return existing.to_string();
    }
    let eol = eol_of(existing);
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let mut found = false;
    for line in lines.iter_mut() {
        let trimmed = line.trim_start();
        if is_comment(trimmed) {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix(key) else { continue };
        let rest = rest.trim_start();
        if rest.starts_with([':', '=']) {
            let indent = line.len() - trimmed.len();
            *line = format!("{}{key}: \"{value}\"", &line[..indent]);
            found = true;
        }
    }
    if !found {
        lines.push(format!("{key}: \"{value}\""));
    }
    join_lines(&lines, eol)
}

/// Façon de réécrire un fichier.
pub(super) enum Edit {
    Yaml { path: &'static [&'static str], create_top_level: bool },
    Hocon { key: &'static str },
    Properties(&'static [(&'static str, &'static str)]),
}

/// Fichiers de config connus (relatifs au dossier du serveur) et ce qu'on y force.
pub(super) const HARDENED: &[(&str, Edit)] = &[
    // Dynmap : `webserver-bindaddress: 0.0.0.0` par défaut.
    ("config/dynmap/configuration.txt", Edit::Yaml { path: &["webserver-bindaddress"], create_top_level: true }),
    // BlueMap : `ip` du serveur web intégré.
    ("config/bluemap/webserver.conf", Edit::Hocon { key: "ip" }),
    // Squaremap : `settings.internal-webserver.bind`.
    (
        "config/squaremap/config.yml",
        Edit::Yaml { path: &["settings", "internal-webserver", "bind"], create_top_level: false },
    ),
    // Simple Voice Chat (au cas où son jar serait chargé quand même).
    (
        "config/voicechat/voicechat-server.properties",
        Edit::Properties(&[("bind_address", LOOPBACK), ("voice_host", "")]),
    ),
];

/// Nouveau contenu de `rel` (chemin relatif de [`HARDENED`]) d'après `existing`, `None` si `rel` n'est pas connu.
pub fn render_hardened(rel: &str, existing: &str) -> Option<String> {
    let (_, edit) = HARDENED.iter().find(|(p, _)| *p == rel)?;
    Some(match edit {
        Edit::Yaml { path, create_top_level } => render_yaml_key(existing, path, LOOPBACK, *create_top_level),
        Edit::Hocon { key } => render_hocon_key(existing, key, LOOPBACK),
        Edit::Properties(kv) => {
            let forced: Vec<(&str, String)> = kv.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
            rewrite_properties(existing, &forced)
        }
    })
}

/// Taille maximale d'un fichier de config réécrit.
pub(super) const MAX_CONFIG_BYTES: u64 = 1 << 20;

/// Réécrit, dans le dossier du serveur `dir`, les configs connues qui existent et ne sont pas déjà liées à la boucle
/// locale. Rend les chemins relatifs réécrits. Un fichier absent, trop gros ou illisible est laissé tel quel : le
/// contrôle après `Done (` reste le filet.
pub async fn harden_configs(dir: &Path) -> Result<Vec<String>> {
    let mut rewritten = Vec::new();
    for (rel, _) in HARDENED {
        let path = dir.join(rel);
        let Ok(meta) = tokio::fs::metadata(&path).await else { continue };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            continue;
        }
        let Ok(existing) = tokio::fs::read_to_string(&path).await else { continue };
        let Some(new) = render_hardened(rel, &existing) else { continue };
        if new != existing {
            crate::hearth::server::write_atomic(&path, new.as_bytes()).await?;
            rewritten.push((*rel).to_string());
        }
    }
    Ok(rewritten)
}

// ---------------------------------------------------------------------------------------------------------------
// Sockets en écoute
// ---------------------------------------------------------------------------------------------------------------
