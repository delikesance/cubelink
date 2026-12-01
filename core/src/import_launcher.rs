//! Ticket #138 : importer les instances de Prism / MultiMC, de la CurseForge App et de la Modrinth App.
//!
//! Tout est lecture seule côté source : un adaptateur par lanceur lit la version de Minecraft, le loader et le
//! nom ([`scan_known`], [`scan_folder`]), puis [`import_instance`] crée une instance Cubelink et y place `mods/`,
//! `config/`, `saves/`, `resourcepacks/`, `shaderpacks/`, `options.txt` et `servers.dat`.
//!
//! Règles de sûreté :
//! - la source n'est jamais écrite, et jamais liée à l'instance : un lien physique partagerait l'inode et le jeu
//!   réécrirait les fichiers du lanceur d'origine ;
//! - les jars (et zips de packs) sont copiés UNE fois dans le magasin par hash, puis liés (lien physique, repli copie
//!   entre volumes) vers l'instance : ils sont immuables et dédoublonnés avec le reste de Cubelink ;
//! - tout le reste (configs, mondes, options, fichiers écrits par les shaders) est copié ;
//! - liens symboliques non suivis, noms de fichiers hostiles ignorés, liste blanche de dossiers, plafonds de taille ;
//! - échec ou annulation : l'instance est supprimée et les références du magasin relâchées.
//!
//! Le schéma de `app.db` (Modrinth App) n'est pas un contrat : base lue sur une copie, colonnes vérifiées, et un
//! schéma inattendu donne une liste vide plutôt qu'une erreur.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::instance::InstanceStore;
use crate::mods::validate_file_name;
use crate::mrpack::{has_dangerous_ext, sanitize_name, FilesProgress};
use crate::store::index::{object_rel_path, StoreIndex};
use crate::store::link::{copy_into, link_into};
use crate::types::{Error, Instance, Loader, LoaderSpec, Result};

/// Taille maximale d'un fichier JSON ou INI de lanceur lu.
const MAX_META_BYTES: u64 = 8 * 1024 * 1024;
/// Taille maximale de `app.db` copiée pour être lue.
const MAX_DB_BYTES: u64 = 256 * 1024 * 1024;
/// Nombre maximal de fichiers d'une instance importée.
const MAX_FILES: usize = 200_000;
/// Plafond par défaut du volume copié (les mondes peuvent peser plusieurs Go).
pub const DEFAULT_MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Sous-dossiers du dossier de jeu repris.
const IMPORT_DIRS: &[&str] = &["mods", "config", "saves", "resourcepacks", "shaderpacks"];
/// Fichiers à la racine du dossier de jeu repris.
const IMPORT_FILES: &[&str] = &["options.txt", "servers.dat"];

/// Lanceur d'origine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Launcher {
    Prism,
    Curseforge,
    Modrinth,
}

/// Une instance trouvée chez un autre lanceur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DetectedInstance {
    pub launcher: Launcher,
    pub name: String,
    /// Dossier de l'instance chez le lanceur d'origine (c'est ce chemin que l'import relit).
    pub path: String,
    pub minecraft: String,
    /// Loader et sa version ; la version est vide quand le lanceur ne la donne pas (Cubelink choisit la recommandée).
    pub loader: LoaderSpec,
    /// Nombre de mods (`.jar`, activés ou non).
    pub mod_count: u32,
    /// L'instance contient au moins un monde.
    pub has_saves: bool,
    /// Raison pour laquelle l'instance ne peut pas être importée (loader que Cubelink ne gère pas).
    pub unsupported: Option<String>,
}

impl DetectedInstance {
    /// Dossier de jeu (celui qui contient `mods/`, `saves/`…), déduit du lanceur et du dossier de l'instance.
    pub fn game_dir(&self) -> PathBuf {
        let p = Path::new(&self.path);
        match self.launcher {
            Launcher::Prism => prism_game_dir(p),
            Launcher::Curseforge | Launcher::Modrinth => p.to_path_buf(),
        }
    }
}

// ---------- Lecture bornée ----------

fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut buf = Vec::new();
    File::open(path).ok()?.take(max).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&read_limited(path, MAX_META_BYTES)?).ok()
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// Sous-dossiers directs (sans suivre les liens symboliques ni les dossiers cachés), triés.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.file_name() != "_LAUNCHER_TEMP")
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn is_jar(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".jar") || l.ends_with(".jar.disabled")
}

fn count_mods(game: &Path) -> u32 {
    let Ok(rd) = fs::read_dir(game.join("mods")) else { return 0 };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|e| is_jar(&e.file_name().to_string_lossy()))
        .count() as u32
}

fn has_saves(game: &Path) -> bool {
    !subdirs(&game.join("saves")).is_empty()
}

fn finish(
    launcher: Launcher,
    name: String,
    dir: &Path,
    game: &Path,
    minecraft: String,
    loader: Result<LoaderSpec>,
) -> DetectedInstance {
    let (loader, unsupported) = match loader {
        Ok(l) => (l, None),
        Err(e) => (LoaderSpec { loader: Loader::Vanilla, version: String::new() }, Some(e.to_string())),
    };
    DetectedInstance {
        launcher,
        name,
        path: dir.display().to_string(),
        minecraft,
        loader,
        mod_count: count_mods(game),
        has_saves: has_saves(game),
        unsupported,
    }
}

/// Retire un préfixe `<minecraft>-` de la version d'un loader (Forge ancien : `1.12.2-14.23.5.2860`).
fn strip_mc(version: &str, minecraft: &str) -> String {
    let v = version.trim();
    v.strip_prefix(&format!("{minecraft}-")).unwrap_or(v).to_string()
}

fn loader_from_name(name: &str, version: &str, minecraft: &str) -> Result<LoaderSpec> {
    let loader = match name.trim().to_ascii_lowercase().as_str() {
        "" | "vanilla" => return Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        "forge" => Loader::Forge,
        "neoforge" => Loader::NeoForge,
        "fabric" => Loader::Fabric,
        "quilt" => Loader::Quilt,
        other => return Err(Error::Invalid(format!("le loader « {other} » n'est pas géré par Cubelink"))),
    };
    let version = strip_mc(version, minecraft);
    if !version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')) {
        return Err(Error::Invalid("version du loader illisible".into()));
    }
    Ok(LoaderSpec { loader, version })
}

// ---------- Prism / MultiMC ----------

fn prism_game_dir(instance: &Path) -> PathBuf {
    for sub in ["minecraft", ".minecraft"] {
        let p = instance.join(sub);
        if real_dir(&p) {
            return p;
        }
    }
    instance.join("minecraft")
}

/// Valeur d'une clé d'un fichier INI (`instance.cfg`), tolérant au BOM et aux fins de ligne Windows.
fn ini_value(text: &str, key: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// Lit une instance Prism / MultiMC : `instance.cfg` + `mmc-pack.json`.
fn read_prism(dir: &Path) -> Option<DetectedInstance> {
    let cfg = String::from_utf8_lossy(&read_limited(&dir.join("instance.cfg"), MAX_META_BYTES)?).into_owned();
    let pack = read_json(&dir.join("mmc-pack.json"))?;
    let comps = pack.get("components")?.as_array()?;
    let version_of = |uid: &str| {
        comps.iter().find(|c| str_of(c, "uid") == Some(uid)).and_then(|c| str_of(c, "version")).map(str::to_string)
    };
    let minecraft = version_of("net.minecraft")?;
    let loader = prism_loader(&version_of, &minecraft);
    let name = ini_value(&cfg, "name")
        .unwrap_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let game = prism_game_dir(dir);
    Some(finish(Launcher::Prism, name, dir, &game, minecraft, loader))
}

fn prism_loader(version_of: &dyn Fn(&str) -> Option<String>, minecraft: &str) -> Result<LoaderSpec> {
    for (uid, loader) in [
        ("net.neoforged", Loader::NeoForge),
        ("net.fabricmc.fabric-loader", Loader::Fabric),
        ("org.quiltmc.quilt-loader", Loader::Quilt),
        ("net.minecraftforge", Loader::Forge),
    ] {
        if let Some(v) = version_of(uid) {
            let name = match loader {
                Loader::NeoForge => "neoforge",
                Loader::Fabric => "fabric",
                Loader::Quilt => "quilt",
                _ => "forge",
            };
            return loader_from_name(name, &v, minecraft);
        }
    }
    for (uid, label) in
        [("com.mumfrey.liteloader", "LiteLoader"), ("net.legacyfabric.legacy-fabric-loader", "Legacy Fabric")]
    {
        if version_of(uid).is_some() {
            return Err(Error::Invalid(format!("le loader « {label} » n'est pas géré par Cubelink")));
        }
    }
    Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() })
}

// ---------- CurseForge App ----------

/// `baseModLoader.name` : « forge-47.2.0 », « neoforge-21.1.77 », « fabric-0.16.5-1.21.1 » (Fabric et Quilt ajoutent
/// le Minecraft à la fin).
fn cf_loader(id: &str, forge_version: Option<&str>, minecraft: &str) -> Result<LoaderSpec> {
    let (name, rest) = id.split_once('-').unwrap_or((id, ""));
    let version = match name.to_ascii_lowercase().as_str() {
        "vanilla" => return Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        "fabric" | "quilt" => rest.split('-').next().unwrap_or(""),
        "forge" => forge_version.unwrap_or(rest),
        _ => rest,
    };
    if version.is_empty() {
        return Err(Error::Invalid(format!("loader CurseForge invalide : {id:?}")));
    }
    loader_from_name(name, version, minecraft)
}

fn read_curseforge(dir: &Path) -> Option<DetectedInstance> {
    let j = read_json(&dir.join("minecraftinstance.json"))?;
    let base = j.get("baseModLoader").filter(|v| v.is_object());
    let minecraft = str_of(&j, "gameVersion").or_else(|| base.and_then(|b| str_of(b, "minecraftVersion")))?.to_string();
    let loader = match base.and_then(|b| str_of(b, "name")) {
        None => Ok(LoaderSpec { loader: Loader::Vanilla, version: String::new() }),
        Some(id) => cf_loader(id, base.and_then(|b| str_of(b, "forgeVersion")), &minecraft),
    };
    let name =
        str_of(&j, "name").map(str::to_string).or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(finish(Launcher::Curseforge, name, dir, dir, minecraft, loader))
}

// ---------- Modrinth App ----------

struct TempDb(PathBuf);
impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Lit les profils de `app.db` sur une COPIE (avec son journal WAL : l'app peut tourner), jamais sur l'original.
/// `None` si la base est absente, illisible ou d'un schéma inattendu.
fn read_modrinth_profiles(db: &Path) -> Option<Vec<[Option<String>; 5]>> {
    let meta = fs::symlink_metadata(db).ok()?;
    if !meta.is_file() || meta.len() > MAX_DB_BYTES {
        return None;
    }
    let tmp = TempDb(std::env::temp_dir().join(format!("cubelink-mrdb-{}", uuid::Uuid::new_v4())));
    fs::create_dir_all(&tmp.0).ok()?;
    let copy = tmp.0.join("app.db");
    fs::copy(db, &copy).ok()?;
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    if fs::symlink_metadata(&wal).map(|m| m.is_file() && m.len() <= MAX_DB_BYTES).unwrap_or(false) {
        let _ = fs::copy(&wal, tmp.0.join("app.db-wal"));
    }
    let conn = rusqlite::Connection::open(&copy).ok()?;
    let cols: BTreeSet<String> = {
        let mut st = conn.prepare("PRAGMA table_info(profiles)").ok()?;
        let rows = st.query_map([], |r| r.get::<_, String>(1)).ok()?;
        rows.flatten().collect()
    };
    if !["path", "name", "game_version", "mod_loader"].iter().all(|c| cols.contains(*c)) {
        return None;
    }
    let version_col = if cols.contains("mod_loader_version") { "mod_loader_version" } else { "NULL" };
    let sql = format!("SELECT path, name, game_version, mod_loader, {version_col} FROM profiles");
    let mut st = conn.prepare(&sql).ok()?;
    let rows = st
        .query_map([], |r| {
            let mut out: [Option<String>; 5] = Default::default();
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = r.get::<_, Option<String>>(i).ok().flatten();
            }
            Ok(out)
        })
        .ok()?;
    Some(rows.flatten().collect())
}

/// Profils de la Modrinth App : `root` contient `app.db` et `profiles/`.
fn scan_modrinth(root: &Path) -> Vec<DetectedInstance> {
    let Some(rows) = read_modrinth_profiles(&root.join("app.db")) else { return Vec::new() };
    let mut out = Vec::new();
    for [path, name, mc, loader, version] in rows {
        let (Some(path), Some(mc)) = (path, mc) else { continue };
        let mc = mc.trim().to_string();
        // Le nom du dossier vient d'une base non fiable : un simple nom, sans séparateur ni `..`.
        if mc.is_empty() || validate_file_name(&path).is_err() {
            continue;
        }
        let dir = root.join("profiles").join(&path);
        if !real_dir(&dir) {
            continue;
        }
        let loader = loader_from_name(loader.as_deref().unwrap_or(""), version.as_deref().unwrap_or(""), &mc);
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| path.clone());
        out.push(finish(Launcher::Modrinth, name, &dir, &dir, mc, loader));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

// ---------- Détection ----------

/// Dossiers de base servant à chercher les lanceurs (injectables pour les tests).
#[derive(Debug, Clone, Default)]
pub struct Roots {
    /// `%APPDATA%` (Windows).
    pub appdata: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// `$XDG_DATA_HOME`, par défaut `~/.local/share` (Linux).
    pub data_home: Option<PathBuf>,
}

impl Roots {
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = var("USERPROFILE").or_else(|| var("HOME"));
        let data_home = var("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| h.join(".local/share")));
        Self { appdata: var("APPDATA"), home, data_home }
    }
}

fn scan_prism_dir(instances: &Path) -> Vec<DetectedInstance> {
    subdirs(instances).iter().filter_map(|d| read_prism(d)).collect()
}

fn scan_curseforge_dir(instances: &Path) -> Vec<DetectedInstance> {
    subdirs(instances).iter().filter_map(|d| read_curseforge(d)).collect()
}

fn dedup(list: Vec<DetectedInstance>) -> Vec<DetectedInstance> {
    let mut seen = BTreeSet::new();
    list.into_iter()
        .filter(|d| {
            seen.insert((d.launcher as u8, fs::canonicalize(&d.path).unwrap_or_else(|_| PathBuf::from(&d.path))))
        })
        .collect()
}

/// Cherche les instances dans les dossiers habituels des trois lanceurs. Un dossier absent est ignoré sans erreur.
pub fn scan_known(roots: &Roots) -> Vec<DetectedInstance> {
    let mut prism: Vec<PathBuf> = Vec::new();
    let mut modrinth: Vec<PathBuf> = Vec::new();
    let mut cf: Vec<PathBuf> = Vec::new();
    if let Some(a) = &roots.appdata {
        prism.push(a.join("PrismLauncher"));
        modrinth.push(a.join("ModrinthApp"));
    }
    if let Some(d) = &roots.data_home {
        prism.push(d.join("PrismLauncher"));
        modrinth.push(d.join("ModrinthApp"));
    }
    if let Some(h) = &roots.home {
        prism.push(h.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"));
        modrinth.push(h.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"));
        cf.push(h.join("curseforge/minecraft/Instances"));
    }
    let mut out = Vec::new();
    for r in prism {
        out.extend(scan_prism_dir(&r.join("instances")));
    }
    for r in modrinth {
        out.extend(scan_modrinth(&r));
    }
    for r in cf {
        out.extend(scan_curseforge_dir(&r));
    }
    dedup(out)
}

/// Instances d'un dossier choisi à la main : une instance, un dossier d'instances (`instances/`, `Instances/`) ou la
/// racine d'un lanceur (Prism, Modrinth App, CurseForge).
pub fn scan_folder(path: &Path) -> Vec<DetectedInstance> {
    if !real_dir(path) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(i) = read_prism(path).or_else(|| read_curseforge(path)) {
        out.push(i);
    } else {
        out.extend(scan_prism_dir(path));
        out.extend(scan_curseforge_dir(path));
        for sub in ["instances", "Instances", "minecraft/Instances"] {
            let d = path.join(sub);
            out.extend(scan_prism_dir(&d));
            out.extend(scan_curseforge_dir(&d));
        }
        out.extend(scan_modrinth(path));
        // Un profil Modrinth choisi seul : `<racine>/profiles/<profil>`.
        if let (Some(profiles), Some(root)) = (path.parent(), path.parent().and_then(Path::parent)) {
            if profiles.file_name().is_some_and(|n| n == "profiles") {
                out.extend(
                    scan_modrinth(root).into_iter().filter(|d| Path::new(&d.path).file_name() == path.file_name()),
                );
            }
        }
    }
    dedup(out)
}

/// Relit une instance depuis son dossier (la commande d'import ne fait jamais confiance à un objet venu du front).
pub fn load_instance(path: &Path, launcher: Launcher) -> Result<DetectedInstance> {
    if !real_dir(path) {
        return Err(Error::NotFound("dossier de l'instance".into()));
    }
    let found = match launcher {
        Launcher::Prism => read_prism(path),
        Launcher::Curseforge => read_curseforge(path),
        Launcher::Modrinth => path.parent().and_then(Path::parent).and_then(|root| {
            scan_modrinth(root).into_iter().find(|d| Path::new(&d.path).file_name() == path.file_name())
        }),
    };
    found.ok_or_else(|| Error::Invalid("ce dossier n'est pas une instance lisible de ce lanceur".into()))
}

// ---------- Import ----------

struct Planned {
    rel: String,
    src: PathBuf,
    size: u64,
    /// Fichier immuable : ingéré dans le magasin puis lié. Sinon copie.
    store: bool,
}

/// Segment de chemin acceptable : ce que `safe_join` accepterait, sans caractère de contrôle.
fn clean_segment(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains([':', '\\', '/', '\0'])
        && !name.chars().any(|c| c.is_control())
}

/// Fichiers jamais rejoués : verrou de monde en cours d'usage dans l'autre lanceur.
fn ignored_name(name: &str) -> bool {
    name == "session.lock" || name.contains(".cubelink-tmp-")
}

fn immutable_kind(dir: &str, name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    match dir {
        "mods" => l.ends_with(".jar") || l.ends_with(".jar.disabled"),
        "resourcepacks" | "shaderpacks" => l.ends_with(".zip"),
        _ => false,
    }
}

/// Liste ce qui sera importé. Ne suit aucun lien symbolique ; ignore (sans échouer) les noms douteux.
fn plan_files(game: &Path, max_bytes: u64, cancel: &AtomicBool) -> Result<Vec<Planned>> {
    let mut out: Vec<Planned> = Vec::new();
    let mut total = 0u64;
    let mut add = |out: &mut Vec<Planned>, rel: String, src: PathBuf, size: u64, store: bool| -> Result<()> {
        total = total.saturating_add(size);
        if total > max_bytes {
            return Err(Error::Invalid(format!(
                "l'instance pèse plus de {} Go : import refusé",
                max_bytes / (1024 * 1024 * 1024)
            )));
        }
        if out.len() >= MAX_FILES {
            return Err(Error::Invalid("l'instance contient trop de fichiers".into()));
        }
        out.push(Planned { rel, src, size, store });
        Ok(())
    };
    for file in IMPORT_FILES {
        let p = game.join(file);
        if let Ok(m) = fs::symlink_metadata(&p) {
            if m.is_file() {
                add(&mut out, (*file).to_string(), p, m.len(), false)?;
            }
        }
    }
    for dir in IMPORT_DIRS {
        let root = game.join(dir);
        if !real_dir(&root) {
            continue;
        }
        let mut stack = vec![(root, String::from(*dir))];
        while let Some((cur, rel)) = stack.pop() {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let Ok(rd) = fs::read_dir(&cur) else { continue };
            for e in rd.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
                if !clean_segment(&name) || ignored_name(&name) {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                let child_rel = format!("{rel}/{name}");
                if ft.is_dir() {
                    stack.push((e.path(), child_rel));
                } else if ft.is_file() && !has_dangerous_ext(&name) {
                    let Ok(m) = e.metadata() else { continue };
                    add(&mut out, child_rel, e.path(), m.len(), immutable_kind(dir, &name))?;
                }
                // Lien symbolique ou fichier spécial : ignoré.
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// Copie `src` dans le magasin (hash calculé pendant la copie : un fichier modifié entre-temps reste cohérent),
/// puis inscrit l'objet dans l'index. Renvoie `(sha256, taille)`.
fn ingest(src: &Path, store_root: &Path, index: &StoreIndex, cancel: &AtomicBool) -> Result<(String, u64)> {
    let tmp_dir = store_root.join(".tmp");
    fs::create_dir_all(&tmp_dir)?;
    let tmp = tmp_dir.join(format!("{}.part", uuid::Uuid::new_v4()));
    let copied = (|| -> Result<(String, u64)> {
        let mut r = File::open(src)?;
        let mut w = File::create(&tmp)?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut size = 0u64;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            w.write_all(&buf[..n])?;
            size += n as u64;
        }
        w.flush()?;
        Ok((hex::encode(h.finalize()), size))
    })();
    let (sha, size) = match copied {
        Ok(x) => x,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let rel = object_rel_path(&sha)?;
    let dest = store_root.join(&rel);
    let placed = (|| -> Result<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if !dest.exists() {
            if let Err(e) = fs::rename(&tmp, &dest) {
                if !dest.exists() {
                    return Err(e.into());
                }
            }
        }
        index.insert(&sha, &rel, size)
    })();
    let _ = fs::remove_file(&tmp);
    placed?;
    Ok((sha, size))
}

/// Paramètres d'un import.
#[derive(Clone)]
pub struct ImportParams {
    /// Nom choisi par le joueur ; sinon celui du lanceur d'origine.
    pub name: Option<String>,
    pub ram_mb: u32,
    pub max_bytes: u64,
}

impl Default for ImportParams {
    fn default() -> Self {
        Self { name: None, ram_mb: crate::instance::RAM_DEFAULT, max_bytes: DEFAULT_MAX_BYTES }
    }
}

/// Importe `det` : crée l'instance puis place les fichiers. Tout échec ou annulation supprime l'instance et relâche
/// les références prises dans le magasin. La source n'est jamais modifiée.
pub fn import_instance(
    det: &DetectedInstance,
    params: &ImportParams,
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    progress: Option<FilesProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<Instance> {
    if let Some(why) = &det.unsupported {
        return Err(Error::Invalid(why.clone()));
    }
    let game = det.game_dir();
    let plan = plan_files(&game, params.max_bytes, &cancel)?;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let name = sanitize_name(params.name.as_deref().unwrap_or(&det.name));
    let instance = match instances.create(&name, &det.minecraft, det.loader.clone(), params.ram_mb) {
        Err(Error::Invalid(_)) => instances.create("Modpack", &det.minecraft, det.loader.clone(), params.ram_mb)?,
        other => other?,
    };
    let mut installed: Vec<String> = Vec::new();
    let res = place_files(&instance, &plan, instances, store_root, index, &progress, &cancel, &mut installed);
    match res {
        Ok(()) => instances.get(&instance.id),
        Err(e) => {
            for sha in &installed {
                let _ = index.release_ref(sha);
            }
            let _ = instances.delete(&instance.id);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn place_files(
    instance: &Instance,
    plan: &[Planned],
    instances: &InstanceStore,
    store_root: &Path,
    index: &StoreIndex,
    progress: &Option<FilesProgress>,
    cancel: &AtomicBool,
    installed: &mut Vec<String>,
) -> Result<()> {
    let game_dir = instances.game_dir(&instance.id)?;
    let total = plan.len() as u32;
    let step = (total / 200).max(1);
    let mut bytes = 0u64;
    for (i, f) in plan.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        // Le fichier a pu être remplacé par un lien depuis le listage : on ne suit rien.
        match fs::symlink_metadata(&f.src) {
            Ok(m) if m.is_file() => {}
            // Disparu pendant la copie (l'autre lanceur tourne) : on passe.
            _ => continue,
        }
        if f.store {
            let (sha, _) = ingest(&f.src, store_root, index, cancel)?;
            let obj = store_root.join(object_rel_path(&sha)?);
            link_into(&game_dir, &f.rel, &obj)?;
            index.add_ref(&sha)?;
            installed.push(sha);
        } else {
            copy_into(&game_dir, &f.rel, &f.src)?;
        }
        bytes += f.size;
        let done = i as u32 + 1;
        if let Some(p) = progress {
            if done.is_multiple_of(step) {
                p(done, total);
            }
        }
    }
    if let Some(p) = progress {
        p(total, total);
    }
    tracing::info!("import d'instance : {} fichiers, {} octets", plan.len(), bytes);
    Ok(())
}

#[cfg(test)]
mod tests;
