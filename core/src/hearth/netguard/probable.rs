//! Identification du mod probable derrière un port exposé.

use super::*;
use std::path::{Path, PathBuf};

/// Mods connus pour ouvrir un port : (mot cherché en minuscules, nom affiché, port par défaut).
pub(super) const KNOWN_PORTS: &[(&str, &str, u16)] = &[
    ("bluemap", "BlueMap", 8100),
    ("dynmap", "Dynmap", 8123),
    ("squaremap", "Squaremap", 8080),
    ("voicechat", "Simple Voice Chat", 24454),
];

pub(super) fn friendly(name: &str) -> String {
    let low = name.to_ascii_lowercase();
    KNOWN_PORTS.iter().find(|(k, _, _)| low.contains(k)).map_or_else(|| name.to_string(), |(_, n, _)| (*n).to_string())
}

/// `line` contient le nombre `port` comme mot entier (pas `18100`, pas `81000`).
pub(super) fn has_port_token(line: &str, port: u16) -> bool {
    let p = port.to_string();
    line.match_indices(&p).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + p.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// Le mod probable derrière une écoute sur `port` : le dossier ou le fichier de `config/` qui déclare ce port (ligne
/// contenant « port »), puis les lignes du journal qui le citent avec le nom d'un mod connu, puis le port par défaut
/// d'un mod connu. `None` : inconnu. Heuristique d'affichage seulement.
pub fn probable_mod(port: u16, dir: &Path, log: &[String]) -> Option<String> {
    if let Some(m) = config_mentioning(&dir.join("config"), port, 3) {
        return Some(friendly(&m));
    }
    for line in log {
        let low = line.to_ascii_lowercase();
        if has_port_token(&low, port) {
            if let Some((_, name, _)) = KNOWN_PORTS.iter().find(|(k, _, _)| low.contains(k)) {
                return Some((*name).to_string());
            }
        }
    }
    KNOWN_PORTS.iter().find(|(_, _, p)| *p == port).map(|(_, n, _)| (*n).to_string())
}

/// Premier élément de `root` (dossier ou fichier, ordre alphabétique) dont un fichier de config déclare `port`.
pub(super) fn config_mentioning(root: &Path, port: u16, depth: u32) -> Option<String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(root).ok()?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for top in entries {
        let name = top.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name =
            if top.is_dir() { top.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name) } else { name };
        if file_declares_port(&top, port, depth) {
            return Some(name);
        }
    }
    None
}

pub(super) fn file_declares_port(path: &Path, port: u16, depth: u32) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if meta.is_dir() {
        if depth == 0 {
            return false;
        }
        let Ok(rd) = std::fs::read_dir(path) else { return false };
        let mut children: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        return children.iter().any(|c| file_declares_port(c, port, depth - 1));
    }
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return false;
    }
    let text_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["toml", "conf", "yml", "yaml", "txt", "properties", "json", "json5", "cfg"]
            .iter()
            .any(|x| x.eq_ignore_ascii_case(e))
    });
    if !text_ext {
        return false;
    }
    std::fs::read_to_string(path)
        .map(|t| t.lines().any(|l| l.to_ascii_lowercase().contains("port") && has_port_token(l, port)))
        .unwrap_or(false)
}

/// Note du journal quand un mod écoute hors de la boucle locale : « BlueMap écoute sur le port 8100 de ton réseau ». Le
/// serveur n'est pas arrêté : le groupe est libre de ses mods, les amis passent de toute façon par le tunnel.
pub fn exposure_message(l: &Listener, mod_name: Option<&str>) -> String {
    let who = mod_name.map_or_else(|| "Un mod du serveur".to_string(), str::to_string);
    let kind = if l.proto == Proto::Udp { "UDP " } else { "" };
    format!("{who} écoute sur le port {kind}{} de ton réseau ; le serveur continue (les amis passent par le tunnel de Cubelink).", l.port)
}
