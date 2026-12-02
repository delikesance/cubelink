//! Gestion des mods d'une instance : liste, activation, suppression, ajout manuel, provenance.
//!
//! La provenance est écrite dans `<instance>/.cubelink-mods.json` (hors du dossier de jeu, donc jamais
//! partagée en P2P) : `{ "<fichier>": { "source": "curseforge"|"modrinth"|"custom", "id": "..." } }`.
//! La clé est le nom du fichier ACTIVÉ (sans `.disabled`) : activer / désactiver ne la modifie pas.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::types::{Error, Result};

pub const PROVENANCE_FILE: &str = ".cubelink-mods.json";
/// Taille maximale d'un mod ajouté à la main.
pub const MAX_CUSTOM_BYTES: u64 = 512 * 1024 * 1024;
const DISABLED: &str = ".disabled";
/// Extensions exécutables refusées dans un nom de fichier.
const DANGEROUS_EXT: &[&str] = &["exe", "bat", "cmd", "dll", "ps1", "com", "scr", "msi", "vbs", "lnk", "sh"];

static LOCK: Mutex<()> = Mutex::new(());

fn guard() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ModEntry {
    /// Nom actuel du fichier (finit par `.disabled` si le mod est désactivé).
    pub file: String,
    pub enabled: bool,
    pub size: u64,
    /// Ajouté à la main par l'utilisateur.
    pub custom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Provenance {
    pub source: String,
    pub id: String,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// Nom de fichier simple : pas de séparateur, `..`, `:`, caractère de contrôle, extension exécutable.
pub fn validate_file_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.len() > 200
        || name.starts_with('.')
        || name.contains("..")
        || name.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c.is_control())
        || name.ends_with('.')
        || name.ends_with(' ');
    if bad {
        return Err(invalid(format!("nom de fichier invalide : {name:?}")));
    }
    let base = name.strip_suffix(DISABLED).unwrap_or(name);
    if let Some((_, ext)) = base.rsplit_once('.') {
        if DANGEROUS_EXT.iter().any(|d| ext.eq_ignore_ascii_case(d)) {
            return Err(invalid(format!("extension refusée : {name:?}")));
        }
    }
    Ok(())
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// `Some(base)` si le nom finit par `.jar` ou `.jar.disabled`, `base` étant le nom activé.
fn jar_base(name: &str) -> Option<String> {
    let l = lower(name);
    if l.ends_with(".jar") {
        Some(name.to_string())
    } else if l.ends_with(".jar.disabled") {
        Some(name[..name.len() - DISABLED.len()].to_string())
    } else {
        None
    }
}

fn validate_mod_name(name: &str) -> Result<String> {
    validate_file_name(name)?;
    jar_base(name).ok_or_else(|| invalid("seuls les fichiers .jar (ou .jar.disabled) sont des mods"))
}

fn mods_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("mods")
}

fn prov_path(game_dir: &Path) -> PathBuf {
    game_dir.parent().unwrap_or(game_dir).join(PROVENANCE_FILE)
}

pub fn read_provenance(game_dir: &Path) -> BTreeMap<String, Provenance> {
    std::fs::read(prov_path(game_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_provenance(game_dir: &Path, map: &BTreeMap<String, Provenance>) -> Result<()> {
    let path = prov_path(game_dir);
    if map.is_empty() {
        // Rien à retenir : pas de fichier (l'état d'une instance sans provenance reste identique).
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let json = serde_json::to_vec_pretty(map).map_err(|e| Error::Other(e.to_string()))?;
    std::fs::write(&tmp, json)?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Enregistre la provenance de fichiers (clés : noms activés).
pub fn record_provenance(game_dir: &Path, entries: &[(String, Provenance)]) -> Result<()> {
    let _g = guard();
    let mut map = read_provenance(game_dir);
    for (f, p) in entries {
        map.insert(f.clone(), p.clone());
    }
    write_provenance(game_dir, &map)
}

fn forget(game_dir: &Path, base: &str) -> Result<()> {
    let mut map = read_provenance(game_dir);
    if map.remove(base).is_some() {
        write_provenance(game_dir, &map)?;
    }
    Ok(())
}

/// Oublie la provenance de fichiers (noms activés ou désactivés), sans toucher aux fichiers.
pub fn forget_provenance(game_dir: &Path, files: &[String]) -> Result<()> {
    let _g = guard();
    let mut map = read_provenance(game_dir);
    let mut changed = false;
    for f in files {
        let base = jar_base(f).unwrap_or_else(|| f.clone());
        changed |= map.remove(&base).is_some();
    }
    if changed {
        write_provenance(game_dir, &map)?;
    }
    Ok(())
}

/// Liste les `.jar` et `.jar.disabled` de `mods/`, triés par nom.
pub fn list(game_dir: &Path) -> Result<Vec<ModEntry>> {
    let prov = read_provenance(game_dir);
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(mods_dir(game_dir)) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let Some(base) = jar_base(&name) else { continue };
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let custom = prov.get(&base).is_some_and(|p| p.source == "custom");
        out.push(ModEntry { enabled: name == base, file: name, size: meta.len(), custom });
    }
    out.sort_by_key(|m| lower(&m.file));
    Ok(out)
}

/// Icône d'un mod de `mods/` (data URL), `None` s'il n'en a pas. `file` : nom actuel du fichier.
pub fn icon(game_dir: &Path, file: &str) -> Result<Option<String>> {
    validate_mod_name(file)?;
    Ok(crate::mod_icon::icon_data_url(&mods_dir(game_dir).join(file)))
}

/// Active ou désactive un mod (renomme `.jar` <-> `.jar.disabled`). `file` : nom actuel ou nom activé.
pub fn toggle(game_dir: &Path, file: &str, enabled: bool) -> Result<()> {
    let base = validate_mod_name(file)?;
    let _g = guard();
    let dir = mods_dir(game_dir);
    let on = dir.join(&base);
    let off = dir.join(format!("{base}{DISABLED}"));
    let (from, to) = if enabled { (off, on) } else { (on, off) };
    if !from.is_file() {
        if to.is_file() {
            return Ok(()); // déjà dans l'état voulu
        }
        return Err(Error::NotFound(format!("mod {base}")));
    }
    if to.exists() {
        return Err(invalid(format!(
            "{} existe déjà : supprime l'un des deux fichiers",
            to.file_name().and_then(|n| n.to_str()).unwrap_or("")
        )));
    }
    std::fs::rename(from, to)?;
    Ok(())
}

/// Supprime un mod (activé ou désactivé) et sa provenance.
pub fn remove(game_dir: &Path, file: &str) -> Result<()> {
    let base = validate_mod_name(file)?;
    let _g = guard();
    let dir = mods_dir(game_dir);
    let mut removed = false;
    for p in [dir.join(&base), dir.join(format!("{base}{DISABLED}"))] {
        if p.is_file() {
            std::fs::remove_file(p)?;
            removed = true;
        }
    }
    if !removed {
        return Err(Error::NotFound(format!("mod {base}")));
    }
    forget(game_dir, &base)
}

/// Premier nom libre (`a.jar`, `a-1.jar`, `a-2.jar`…), en tenant compte des fichiers désactivés.
fn unique_name(dir: &Path, base: &str) -> String {
    let taken = |n: &str| dir.join(n).exists() || dir.join(format!("{n}{DISABLED}")).exists();
    if !taken(base) {
        return base.to_string();
    }
    let stem = &base[..base.len() - ".jar".len()];
    (1..).map(|i| format!("{stem}-{i}.jar")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

/// Copie un `.jar` local dans `mods/` (jamais d'écrasement : suffixe `-1`, `-2`…) et le marque `custom`.
pub fn add(game_dir: &Path, src: &Path) -> Result<ModEntry> {
    let name = src.file_name().and_then(|n| n.to_str()).ok_or_else(|| invalid("nom de fichier illisible"))?;
    validate_file_name(name)?;
    if !lower(name).ends_with(".jar") {
        return Err(invalid("seuls les fichiers .jar peuvent être ajoutés comme mods"));
    }
    let meta = std::fs::metadata(src).map_err(|_| Error::NotFound("fichier introuvable".into()))?;
    if !meta.is_file() {
        return Err(invalid("ce n'est pas un fichier"));
    }
    if meta.len() > MAX_CUSTOM_BYTES {
        return Err(invalid("fichier trop gros (512 Mio maximum)"));
    }
    let _g = guard();
    let dir = mods_dir(game_dir);
    std::fs::create_dir_all(&dir)?;
    let final_name = unique_name(&dir, name);
    let tmp = dir.join(format!(".{final_name}.cubelink-add-{}.tmp", std::process::id()));
    if let Err(e) = std::fs::copy(src, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&tmp, dir.join(&final_name)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let mut map = read_provenance(game_dir);
    map.insert(final_name.clone(), Provenance { source: "custom".into(), id: String::new() });
    write_provenance(game_dir, &map)?;
    Ok(ModEntry { file: final_name, enabled: true, size: meta.len(), custom: true })
}

/// Clé de provenance d'un fichier de `dir` : nue pour `mods/` (format historique, aucune migration), `dossier/fichier`
/// pour les packs de ressources et les shaders (un nom de fichier ne contient jamais `/`, aucune collision possible).
pub fn provenance_key(dir: &str, name: &str) -> String {
    if dir == "mods" {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Nom de fichier d'une clé de provenance appartenant à `dir`, `None` si elle est d'un autre dossier.
fn key_in_dir<'a>(dir: &str, key: &'a str) -> Option<&'a str> {
    if dir == "mods" {
        (!key.contains('/')).then_some(key)
    } else {
        key.strip_prefix(dir).and_then(|r| r.strip_prefix('/')).filter(|n| !n.is_empty() && !n.contains('/'))
    }
}

/// Fichiers de `mods/` provenant du projet `source`/`id` (noms activés), pour les mises à jour.
pub fn files_of_project(game_dir: &Path, source: &str, id: &str) -> Vec<String> {
    files_of_project_in(game_dir, "mods", source, id)
}

/// Fichiers de `dir` (`mods`, `resourcepacks`, `shaderpacks`) provenant du projet `source`/`id` (noms sans dossier).
pub fn files_of_project_in(game_dir: &Path, dir: &str, source: &str, id: &str) -> Vec<String> {
    read_provenance(game_dir)
        .into_iter()
        .filter(|(_, p)| p.source == source && p.id == id)
        .filter_map(|(k, _)| key_in_dir(dir, &k).map(str::to_string))
        .collect()
}

/// Supprime les anciens fichiers d'un projet (hors `keep`), activés ou désactivés, et leur provenance.
pub fn remove_old_versions(game_dir: &Path, source: &str, id: &str, keep: &[String]) -> Result<()> {
    remove_old_versions_in(game_dir, "mods", source, id, keep)
}

/// Comme `remove_old_versions` pour un dossier donné. `keep` : noms de fichiers sans dossier. Seuls des fichiers
/// sont supprimés (un pack décompressé en dossier reste en place) ; `.disabled` n'existe que pour les mods.
pub fn remove_old_versions_in(game_dir: &Path, dir: &str, source: &str, id: &str, keep: &[String]) -> Result<()> {
    let _g = guard();
    let mut map = read_provenance(game_dir);
    let base = game_dir.join(dir);
    let old: Vec<(String, String)> = map
        .iter()
        .filter(|(_, p)| p.source == source && p.id == id)
        .filter_map(|(k, _)| key_in_dir(dir, k).map(|n| (k.clone(), n.to_string())))
        .filter(|(_, n)| !keep.contains(n))
        .collect();
    for (key, name) in &old {
        if validate_file_name(name).is_err() {
            continue;
        }
        let mut paths = vec![base.join(name)];
        if dir == "mods" {
            paths.push(base.join(format!("{name}{DISABLED}")));
        }
        for p in paths {
            if p.is_file() {
                let _ = std::fs::remove_file(p);
            }
        }
        map.remove(key);
    }
    if !old.is_empty() {
        write_provenance(game_dir, &map)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
