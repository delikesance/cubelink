//! Anciennes versions (SRG) : choix du runtime et validation de la table.

use super::*;
use crate::mojang::versions::sha1_hex;
use crate::types::Result;
use std::path::{Path, PathBuf};

/// Minecraft < 1.13 (« legacy » : sans ProGuard Mojang, noms SRG sous Forge). Version non reconnue = moderne.
pub fn is_legacy(mc_version: &str) -> bool {
    matches!(crate::java::parse_mc_version(mc_version), Some((minor, _)) if minor <= 12)
}

/// Table SRG embarquée pour cette version de Minecraft (`core/resources/lan-map-srg/<mc>.map`).
pub fn srg_table(mc_version: &str) -> Option<&'static str> {
    SRG_TABLES.iter().find(|(v, _)| *v == mc_version.trim()).map(|(_, t)| *t)
}

/// Espace de noms à utiliser pour traduire les membres de l'agent. `has_mappings` : le JSON de version fournit
/// `client_mappings` (ProGuard Mojang). `None` : aucune table (noms Mojang directs, ou version non gérée).
pub fn pick_runtime(loader: crate::types::Loader, mc_version: &str, has_mappings: bool) -> Option<Runtime> {
    use crate::types::Loader;
    match loader {
        Loader::Forge if is_legacy(mc_version) => srg_table(mc_version).map(|_| Runtime::Srg),
        Loader::Forge | Loader::NeoForge => None,
        Loader::Vanilla => has_mappings.then_some(Runtime::Official),
        Loader::Fabric | Loader::Quilt => has_mappings.then_some(Runtime::Intermediary),
    }
}

/// Clés que l'agent exige d'une table SRG (membres : `true` = champ `F`, sinon méthode `M`).
pub(super) const SRG_CLASS_KEYS: &[&str] = &["minecraft", "integrated"];
pub(super) const SRG_MEMBER_KEYS: &[(&str, bool)] = &[
    ("mc.getInstance", false),
    ("mc.getSingleplayerServer", false),
    ("mc.player", true),
    ("is.shareToLan", false),
    ("is.isPublished", false),
    ("server.getDefaultGameType", false),
    ("mc.schedule", false),
];

/// Valide une table au format lu par l'agent : entête `# ...`, lignes `C clé classe`, `M clé nom nbParams retour`,
/// `F clé nom` ; toutes les clés requises présentes, `nbParams` numérique.
pub fn validate_srg_table(text: &str) -> std::result::Result<(), String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    if !lines.next().is_some_and(|l| l.starts_with('#')) {
        return Err("entête `# ...` manquant".into());
    }
    let mut classes = std::collections::HashSet::new();
    let mut methods = std::collections::HashSet::new();
    let mut fields = std::collections::HashSet::new();
    for l in lines {
        if l.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = l.split_whitespace().collect();
        match f.as_slice() {
            ["C", key, _class] => {
                classes.insert(*key);
            }
            ["M", key, _name, n, _ret] if n.parse::<u32>().is_ok() => {
                methods.insert(*key);
            }
            ["F", key, _name] => {
                fields.insert(*key);
            }
            _ => return Err(format!("ligne invalide : {l}")),
        }
    }
    for k in SRG_CLASS_KEYS {
        if !classes.contains(k) {
            return Err(format!("classe `{k}` absente"));
        }
    }
    for (k, is_field) in SRG_MEMBER_KEYS {
        let ok = if *is_field { fields.contains(k) } else { methods.contains(k) };
        if !ok {
            return Err(format!("membre `{k}` absent ({})", if *is_field { "F" } else { "M" }));
        }
    }
    Ok(())
}

/// Java minimal pour charger le jar de l'agent, d'après la version du classfile de `LanAgent.class`
/// (52 = Java 8, 61 = Java 17). Jar illisible : 17 (hypothèse prudente, ancien comportement).
pub fn jar_min_java(jar: &Path) -> u32 {
    use std::io::Read;
    let read = || -> Option<u32> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(jar).ok()?).ok()?;
        let mut head = [0u8; 8];
        z.by_name("app/cubelink/agent/LanAgent.class").ok()?.read_exact(&mut head).ok()?;
        (head[..4] == [0xCA, 0xFE, 0xBA, 0xBE])
            .then(|| u32::from(u16::from_be_bytes([head[6], head[7]])).saturating_sub(44))
    };
    read().unwrap_or(17)
}

/// Copie la table SRG de cette version dans le cache (nom lié au contenu) et renvoie son chemin ; `None` sans table.
pub fn ensure_srg_map(cache_dir: &Path, mc_version: &str) -> Result<Option<PathBuf>> {
    let Some(text) = srg_table(mc_version) else { return Ok(None) };
    let safe: String =
        mc_version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    let dest =
        cache_dir.join(format!("{safe}-srg-{}.map", sha1_hex(text.as_bytes()).chars().take(8).collect::<String>()));
    if dest.is_file() {
        return Ok(Some(dest));
    }
    std::fs::create_dir_all(cache_dir)?;
    let tmp = dest.with_extension("map.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &dest)?;
    Ok(Some(dest))
}
