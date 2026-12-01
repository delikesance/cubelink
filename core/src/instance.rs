//! Tâche I1 : création et lecture d'instances sur disque.
//!
//! Layout : `<instances_dir>/<id>/instance.json` (métadonnées) et `<id>/minecraft/` (dossier de jeu).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::types::{Error, Instance, InstanceArt, LoaderSpec, PackOrigin, Result};

const META_FILE: &str = "instance.json";
const META_TMP: &str = "instance.json.tmp";
const GAME_DIR: &str = "minecraft";
const ART_DIR: &str = "art";
const MAX_NAME_CHARS: usize = 64;
const MAX_ID_LEN: usize = 96;
pub const MIN_RAM_MB: u32 = 512;
pub const MAX_RAM_MB: u32 = 65536;
/// RAM d'une instance « Par défaut » : la valeur globale des paramètres, lue au lancement.
pub const RAM_DEFAULT: u32 = 0;

/// Valeur globale « Automatique » : la mémoire se calcule au lancement (`auto_ram_mb`) selon le PC et le nombre de mods.
pub const RAM_AUTO: u32 = 0;
/// RAM physique laissée à Windows et aux autres programmes dans le calcul automatique.
const AUTO_RESERVE_MB: u64 = 4096;
/// Plancher du calcul automatique, même sur un PC très juste.
const AUTO_FLOOR_MB: u32 = 1024;

/// Mémoire « Automatique » (Mo) : 2 Go sans mod, 4 Go sous 100 mods, 6 Go sous 250, 8 Go au-delà ; plafonnée à la RAM
/// physique moins 4 Go (plancher 1 Go : un petit PC garde de quoi lancer le jeu), arrondie à 256 Mo. RAM inconnue :
/// pas de plafond. Rien n'est enregistré : le calcul suit le PC et le modpack à chaque lancement.
pub fn auto_ram_mb(mod_count: u32, physical_mb: Option<u64>) -> u32 {
    let tier: u32 = match mod_count {
        0 => 2048,
        1..=99 => 4096,
        100..=249 => 6144,
        _ => 8192,
    };
    let capped = match physical_mb {
        Some(p) => u64::from(tier).min(p.saturating_sub(AUTO_RESERVE_MB)) as u32,
        None => tier,
    };
    (capped.max(AUTO_FLOOR_MB) / 256 * 256).clamp(MIN_RAM_MB, MAX_RAM_MB)
}

/// RAM réellement donnée au jeu : celle de l'instance si elle en a une ; sinon la valeur globale des paramètres ; sinon
/// (global « Automatique », `RAM_AUTO`) le calcul `auto_ram_mb` sur le nombre de mods et la RAM physique.
pub fn effective_ram_mb(instance_mb: u32, global_mb: u32, mod_count: u32, physical_mb: Option<u64>) -> u32 {
    if instance_mb != RAM_DEFAULT {
        instance_mb
    } else if global_mb != RAM_AUTO {
        global_mb
    } else {
        auto_ram_mb(mod_count, physical_mb)
    }
}

/// Réserve laissée au système quand l'hôte Hearth fait tourner le serveur ET le client sur le même PC.
const HOST_RESERVE_MB: u64 = 3072;

/// Mémoire du serveur Hearth (Mo) : la valeur voulue bornée de 1 à 8 Go, puis réduite pour que serveur + client tiennent
/// dans la RAM physique moins 3 Go (docs/hearth.md § 6.6). Le client garde sa part ; plancher 1 Go, arrondi à 256 Mo.
/// RAM illisible : pas de réduction.
pub fn hearth_server_ram_mb(wanted_mb: u32, client_mb: u32, physical_mb: Option<u64>) -> u32 {
    let wanted = wanted_mb.clamp(1024, 8192);
    let capped = match physical_mb {
        Some(p) => u64::from(wanted).min(p.saturating_sub(u64::from(client_mb) + HOST_RESERVE_MB)) as u32,
        None => wanted,
    };
    capped.max(1024) / 256 * 256
}

/// Avant de rejoindre un ami : désactive l'écran d'accueil « accessibilité » de Minecraft (1.19.4+).
/// Sur un dossier de jeu neuf (sans `options.txt`), il s'affiche au premier lancement et bloque le
/// `--quickPlayMultiplayer` : le jeu ne se connecte jamais. Ne touche à rien d'autre dans `options.txt`.
pub fn skip_accessibility_onboarding(game_dir: &Path) -> std::io::Result<()> {
    let path = game_dir.join("options.txt");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("onboardAccessibility:") {
                found = true;
                "onboardAccessibility:false".to_string()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.push("onboardAccessibility:false".into());
    }
    let new = out.join("\n") + "\n";
    if new != text {
        fs::create_dir_all(game_dir)?;
        fs::write(&path, new)?;
    }
    Ok(())
}

/// Origine d'une instance : créée par l'utilisateur ou reçue d'un ami.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InstanceKind {
    #[default]
    Own,
    Guest,
}

/// Forme sérialisée dans `instance.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredInstance {
    #[serde(flatten)]
    instance: Instance,
    /// Secondes depuis l'epoch Unix.
    created_at: i64,
    #[serde(default)]
    kind: InstanceKind,
    /// Créée à la main dans Cubelink (pas importée d'un modpack) : jamais d'illustration automatique.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    custom: bool,
}

/// Dossier ignoré par `list_with_issues`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedInstance {
    pub dir_name: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct InstanceStore {
    root: PathBuf,
}

impl InstanceStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { root: dir.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Crée une instance de type `Own`.
    pub fn create(&self, name: &str, minecraft: &str, loader: LoaderSpec, ram_mb: u32) -> Result<Instance> {
        self.create_with_kind(name, minecraft, loader, ram_mb, InstanceKind::Own)
    }

    pub fn create_with_kind(
        &self,
        name: &str,
        minecraft: &str,
        loader: LoaderSpec,
        ram_mb: u32,
        kind: InstanceKind,
    ) -> Result<Instance> {
        let name = validate_name(name)?;
        check_ram(ram_mb)?;
        if minecraft.trim().is_empty() {
            return Err(Error::Invalid("version de Minecraft vide".into()));
        }
        fs::create_dir_all(&self.root)?;
        let base = slugify(&name);
        let mut n = 1u32;
        let id = loop {
            let candidate = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            match fs::create_dir(self.root.join(&candidate)) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let instance = Instance {
            id: id.clone(),
            name,
            minecraft: minecraft.trim().to_string(),
            loader,
            ram_mb,
            mod_count: 0,
            java_path: None,
            jvm_args: String::new(),
            wrapper: String::new(),
            art: None,
            pack: None,
        };
        let stored = StoredInstance { instance: instance.clone(), created_at: now_secs(), kind, custom: false };
        let res = fs::create_dir_all(self.root.join(&id).join(GAME_DIR))
            .map_err(Error::from)
            .and_then(|_| self.write_meta(&id, &stored));
        if let Err(e) = res {
            let _ = fs::remove_dir_all(self.root.join(&id));
            return Err(e);
        }
        Ok(instance)
    }

    /// Liste les instances valides. Les dossiers illisibles sont ignorés et journalisés.
    pub fn list(&self) -> Vec<Instance> {
        self.list_with_issues().0
    }

    /// Comme `list`, avec en plus les dossiers ignorés et la raison.
    pub fn list_with_issues(&self) -> (Vec<Instance>, Vec<SkippedInstance>) {
        let mut ok = Vec::new();
        let mut skipped = Vec::new();
        let Ok(entries) = fs::read_dir(&self.root) else {
            return (ok, skipped);
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            match self.get(&dir_name) {
                Ok(i) => ok.push(i),
                Err(e) => {
                    tracing::warn!("instance ignorée ({dir_name}) : {e}");
                    skipped.push(SkippedInstance { dir_name, reason: e.to_string() });
                }
            }
        }
        ok.sort_by(|a, b| a.id.cmp(&b.id));
        skipped.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
        (ok, skipped)
    }

    pub fn get(&self, id: &str) -> Result<Instance> {
        let stored = self.read_meta(id)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    pub fn kind(&self, id: &str) -> Result<InstanceKind> {
        Ok(self.read_meta(id)?.kind)
    }

    /// Instance créée à la main (voir [`Self::mark_custom`]).
    pub fn is_custom(&self, id: &str) -> bool {
        self.read_meta(id).is_ok_and(|m| m.custom)
    }

    /// Marque l'instance comme créée à la main : la recherche automatique d'illustration l'ignore.
    pub fn mark_custom(&self, id: &str) -> Result<()> {
        let mut m = self.read_meta(id)?;
        m.custom = true;
        self.write_meta(id, &m)
    }

    pub fn created_at(&self, id: &str) -> Result<i64> {
        Ok(self.read_meta(id)?.created_at)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        let path = self.root.join(id);
        let meta = fs::symlink_metadata(&path).map_err(|_| Error::NotFound(format!("instance {id}")))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(Error::Invalid(format!("{id} n'est pas un dossier d'instance")));
        }
        let root = fs::canonicalize(&self.root)?;
        let real = fs::canonicalize(&path)?;
        if real.parent() != Some(root.as_path()) {
            return Err(Error::Invalid(format!("{id} hors de la racine des instances")));
        }
        fs::remove_dir_all(&real)?;
        Ok(())
    }

    pub fn update_ram(&self, id: &str, mb: u32) -> Result<Instance> {
        check_ram(mb)?;
        let mut stored = self.read_meta(id)?;
        stored.instance.ram_mb = mb;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Met à jour nom, RAM, Java, arguments JVM et commande d'enrobage. `None` : champ inchangé ; pour `java_path`,
    /// `jvm_args` et `wrapper`, une chaîne vide efface la valeur. L'id (donc le dossier) ne change jamais.
    pub fn update(
        &self,
        id: &str,
        name: Option<&str>,
        ram_mb: Option<u32>,
        java_path: Option<&str>,
        jvm_args: Option<&str>,
        wrapper: Option<&str>,
    ) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        // Tout est validé avant la moindre écriture.
        let name = name.map(validate_name).transpose()?;
        if let Some(mb) = ram_mb {
            check_ram(mb)?;
        }
        let java_path = java_path.map(validate_java_path).transpose()?;
        // Une valeur déjà enregistrée et renvoyée telle quelle (le tiroir renvoie toujours tous les champs) n'est pas
        // revalidée : un ancien guillemet mal fermé ne doit pas empêcher de changer le nom ou la mémoire.
        let jvm_args = jvm_args
            .map(|a| {
                if a.trim() == stored.instance.jvm_args {
                    Ok(stored.instance.jvm_args.clone())
                } else {
                    validate_jvm_args(a)
                }
            })
            .transpose()?;
        let wrapper = wrapper
            .map(|w| {
                if w.trim() == stored.instance.wrapper {
                    Ok(stored.instance.wrapper.clone())
                } else {
                    validate_wrapper(w)
                }
            })
            .transpose()?;
        if let Some(n) = name {
            stored.instance.name = n;
        }
        if let Some(mb) = ram_mb {
            stored.instance.ram_mb = mb;
        }
        if let Some(j) = java_path {
            stored.instance.java_path = (!j.is_empty()).then_some(j);
        }
        if let Some(a) = jvm_args {
            stored.instance.jvm_args = a;
        }
        if let Some(w) = wrapper {
            stored.instance.wrapper = w;
        }
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Dossier de jeu (`<id>/minecraft`). L'id est validé ; le dossier peut ne pas exister.
    pub fn game_dir(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join(id).join(GAME_DIR))
    }

    /// Dossier des illustrations (`<id>/art`), à côté de `instance.json`. Le dossier peut ne pas exister.
    pub fn art_dir(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join(id).join(ART_DIR))
    }

    /// Remplace (ou efface) les métadonnées d'illustration. Les fichiers sont gérés par l'appelant.
    pub fn set_art(&self, id: &str, art: Option<InstanceArt>) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.art = art;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Enregistre (ou efface) l'origine du modpack. Relit `instance.json` : les autres champs sont conservés.
    pub fn set_pack(&self, id: &str, pack: Option<PackOrigin>) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.pack = pack;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Remplace le loader (mise à jour d'un modpack qui change la version du loader). Relit `instance.json`.
    pub fn set_loader(&self, id: &str, loader: LoaderSpec) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.loader = loader;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Nombre de fichiers `.jar` dans `mods/`.
    pub fn mod_count(&self, id: &str) -> Result<u32> {
        let mods = self.game_dir(id)?.join("mods");
        Ok(count_jars(&mods))
    }

    fn with_live_mod_count(&self, id: &str, mut instance: Instance) -> Instance {
        instance.id = id.to_string();
        instance.mod_count = count_jars(&self.root.join(id).join(GAME_DIR).join("mods"));
        instance
    }

    fn read_meta(&self, id: &str) -> Result<StoredInstance> {
        validate_id(id)?;
        let path = self.root.join(id).join(META_FILE);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::NotFound(format!("instance {id}")))
            }
            Err(e) => return Err(e.into()),
        };
        serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(format!("instance.json de {id} corrompu : {e}")))
    }

    /// Écriture atomique : fichier temporaire, fsync, puis renommage.
    fn write_meta(&self, id: &str, stored: &StoredInstance) -> Result<()> {
        let dir = self.root.join(id);
        let tmp = dir.join(META_TMP);
        let data = serde_json::to_vec_pretty(stored).map_err(|e| Error::Other(e.to_string()))?;
        let res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&data)?;
            f.sync_all()?;
            fs::rename(&tmp, dir.join(META_FILE))
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn check_ram(mb: u32) -> Result<()> {
    if mb == RAM_DEFAULT || (MIN_RAM_MB..=MAX_RAM_MB).contains(&mb) {
        Ok(())
    } else {
        Err(Error::Invalid(format!("RAM hors bornes ({MIN_RAM_MB}-{MAX_RAM_MB} Mo) : {mb}")))
    }
}

const MAX_JVM_ARGS_CHARS: usize = 2048;
const MAX_JAVA_PATH_CHARS: usize = 512;

fn validate_java_path(p: &str) -> Result<String> {
    let p = p.trim();
    if p.chars().count() > MAX_JAVA_PATH_CHARS || p.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("chemin Java invalide".into()));
    }
    Ok(p.to_string())
}

fn validate_jvm_args(a: &str) -> Result<String> {
    let a = a.trim();
    if a.chars().count() > MAX_JVM_ARGS_CHARS {
        return Err(Error::Invalid(format!("arguments JVM trop longs (max {MAX_JVM_ARGS_CHARS} caractères)")));
    }
    if a.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("arguments JVM : caractères de contrôle interdits".into()));
    }
    if split_args_shell(a, BACKSLASH_ESCAPES).is_err() {
        return Err(Error::Invalid("arguments JVM : guillemet non fermé".into()));
    }
    Ok(a.to_string())
}

fn validate_wrapper(w: &str) -> Result<String> {
    let w = w.trim();
    if w.chars().count() > MAX_JVM_ARGS_CHARS {
        return Err(Error::Invalid(format!("commande d'enrobage trop longue (max {MAX_JVM_ARGS_CHARS} caractères)")));
    }
    if w.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("commande d'enrobage : caractères de contrôle interdits".into()));
    }
    if split_args_shell(w, BACKSLASH_ESCAPES).is_err() {
        return Err(Error::Invalid("commande d'enrobage : guillemet non fermé".into()));
    }
    Ok(w.to_string())
}

/// Découpe façon shell : espaces hors guillemets = séparateurs, `'...'` littéral, `"..."` littéral
/// (sauf `\"` et `\\` si `backslash_escapes`), `\x` = `x` hors guillemets si `backslash_escapes`.
/// Les guillemets se collent au texte voisin (`-Dk="a b"` donne `-Dk=a b`) et `""` donne un argument vide.
/// Guillemet ou antislash final non fermé : erreur. Aucun shell n'est lancé : on fabrique seulement la liste.
pub fn split_args_shell(s: &str, backslash_escapes: bool) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has_token = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' && backslash_escapes => match chars.next() {
                Some(n @ ('"' | '\\')) => cur.push(n),
                Some(n) => {
                    cur.push('\\');
                    cur.push(n);
                }
                None => return Err("guillemet non fermé".into()),
            },
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                has_token = true;
            }
            None if c == '\\' && backslash_escapes => {
                cur.push(chars.next().ok_or("antislash final")?);
                has_token = true;
            }
            None if c.is_whitespace() => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            None => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if quote.is_some() {
        return Err("guillemet non fermé".into());
    }
    if has_token {
        out.push(cur);
    }
    Ok(out)
}

/// Les antislashs sont des échappements hors Windows ; sous Windows ils restent littéraux (`C:\Users\...`).
const BACKSLASH_ESCAPES: bool = !cfg!(windows);

/// Découpe la chaîne d'arguments JVM (ou la commande d'enrobage) d'une instance, façon shell.
/// Une ancienne valeur mal fermée (impossible à enregistrer maintenant) retombe sur le découpage aux espaces.
pub fn split_jvm_args(args: &str) -> Vec<String> {
    split_args_shell(args, BACKSLASH_ESCAPES).unwrap_or_else(|_| args.split_whitespace().map(str::to_string).collect())
}

fn count_jars(mods: &Path) -> u32 {
    let Ok(entries) = fs::read_dir(mods) else { return 0 };
    entries
        .flatten()
        .filter(|e| {
            e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("jar"))
                && e.file_type().map(|t| t.is_file()).unwrap_or(false)
        })
        .count() as u32
}

fn is_reserved(stem: &str) -> bool {
    let s = stem.trim_end().to_ascii_uppercase();
    matches!(s.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"]
            .iter()
            .any(|p| s.strip_prefix(p).is_some_and(|d| d.len() == 1 && matches!(d.as_bytes()[0], b'1'..=b'9')))
}

/// Valide et normalise (trim) un nom d'instance.
fn validate_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Invalid("nom vide".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid(format!("nom trop long (max {MAX_NAME_CHARS} caractères)")));
    }
    if let Some(c) = name.chars().find(|c| c.is_control() || "<>:\"/\\|?*".contains(*c)) {
        return Err(Error::Invalid(format!("caractère interdit dans le nom : {c:?}")));
    }
    if name.ends_with('.') {
        return Err(Error::Invalid("le nom ne peut pas finir par un point".into()));
    }
    let stem = name.split('.').next().unwrap_or(name);
    if is_reserved(stem) {
        return Err(Error::Invalid(format!("nom réservé : {stem}")));
    }
    Ok(name.to_string())
}

/// Slug ASCII minuscule ; "instance" si rien n'est exploitable.
fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = true;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() || is_reserved(&out) {
        "instance".to_string()
    } else {
        out
    }
}

/// Refuse tout id pouvant sortir de la racine : `..`, séparateurs, chemin absolu, caractères exotiques.
fn validate_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("id d'instance invalide : {id:?}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Loader;

    fn spec() -> LoaderSpec {
        LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() }
    }

    #[test]
    fn accueil_accessibilite_desactive_avant_de_rejoindre() {
        let d = tempfile::tempdir().unwrap();
        let gd = d.path().join("minecraft");
        // Dossier neuf : le fichier est créé avec la seule option.
        skip_accessibility_onboarding(&gd).unwrap();
        assert_eq!(fs::read_to_string(gd.join("options.txt")).unwrap(), "onboardAccessibility:false\n");
        // Réglages existants : seule la ligne d'accueil change, le reste est gardé.
        fs::write(gd.join("options.txt"), "fov:90\nonboardAccessibility:true\nlang:fr_fr\n").unwrap();
        skip_accessibility_onboarding(&gd).unwrap();
        assert_eq!(
            fs::read_to_string(gd.join("options.txt")).unwrap(),
            "fov:90\nonboardAccessibility:false\nlang:fr_fr\n"
        );
        fs::write(gd.join("options.txt"), "fov:90\n").unwrap();
        skip_accessibility_onboarding(&gd).unwrap();
        assert_eq!(fs::read_to_string(gd.join("options.txt")).unwrap(), "fov:90\nonboardAccessibility:false\n");
    }

    fn store() -> (tempfile::TempDir, InstanceStore) {
        let t = tempfile::tempdir().unwrap();
        let s = InstanceStore::new(t.path().join("instances"));
        (t, s)
    }

    #[test]
    fn roundtrip() {
        let (_t, s) = store();
        let i = s.create("Create: Aeronautics".replace(':', "").as_str(), "1.21.1", spec(), 4096).unwrap();
        assert_eq!(i.id, "create-aeronautics");
        assert_eq!(s.get(&i.id).unwrap(), i);
        assert_eq!(s.list(), vec![i.clone()]);
        assert!(s.game_dir(&i.id).unwrap().is_dir());
        assert_eq!(s.kind(&i.id).unwrap(), InstanceKind::Own);
        assert!(s.created_at(&i.id).unwrap() > 0);
        let g = s.create_with_kind("Copain", "1.21.1", spec(), 2048, InstanceKind::Guest).unwrap();
        assert_eq!(s.kind(&g.id).unwrap(), InstanceKind::Guest);
    }

    #[test]
    fn unique_ids() {
        let (_t, s) = store();
        let a = s.create("Mon Pack", "1.21.1", spec(), 2048).unwrap();
        let b = s.create("mon pack", "1.21.1", spec(), 2048).unwrap();
        let c = s.create("Mon  Pack!", "1.21.1", spec(), 2048).unwrap();
        assert_eq!((a.id.as_str(), b.id.as_str(), c.id.as_str()), ("mon-pack", "mon-pack-2", "mon-pack-3"));
    }

    #[test]
    fn invalid_names() {
        let (_t, s) = store();
        let long = "a".repeat(65);
        for bad in [
            "",
            "   ",
            long.as_str(),
            "a/b",
            "a\\b",
            "a:b",
            "a*b",
            "a?b",
            "a<b",
            "a|b",
            "a\"b",
            "a\u{0}b",
            "nom.",
            "CON",
            "nul",
            "Com1",
            "lpt9",
            "con.txt",
        ] {
            assert!(matches!(s.create(bad, "1.21.1", spec(), 2048), Err(Error::Invalid(_))), "{bad:?}");
        }
        assert!(s.create(&"a".repeat(64), "1.21.1", spec(), 2048).is_ok());
        assert!(s.create("Console", "1.21.1", spec(), 2048).is_ok());
        assert!(s.create("日本語", "1.21.1", spec(), 2048).unwrap().id == "instance");
        assert!(s.create("ok", "1.21.1", spec(), 100).is_err());
        assert!(s.list().len() == 3);
    }

    #[test]
    fn list_skips_corrupted() {
        let (_t, s) = store();
        let good = s.create("Bon", "1.21.1", spec(), 2048).unwrap();
        fs::create_dir_all(s.root().join("vide")).unwrap();
        fs::create_dir_all(s.root().join("casse")).unwrap();
        fs::write(s.root().join("casse").join(META_FILE), b"{ pas du json").unwrap();
        fs::write(s.root().join("fichier.txt"), b"x").unwrap();
        let (ok, skipped) = s.list_with_issues();
        assert_eq!(ok, vec![good.clone()]);
        let names: Vec<_> = skipped.iter().map(|k| k.dir_name.as_str()).collect();
        assert_eq!(names, vec!["casse", "vide"]);
        assert_eq!(s.list(), vec![good]);
    }

    #[test]
    fn delete_rules() {
        let (t, s) = store();
        let i = s.create("A supprimer", "1.21.1", spec(), 2048).unwrap();
        let outside = t.path().join("dehors");
        fs::create_dir_all(&outside).unwrap();
        for bad in ["..", "../dehors", "a/b", "a\\b", "", ".", outside.to_str().unwrap()] {
            assert!(matches!(s.delete(bad), Err(Error::Invalid(_))), "{bad:?}");
        }
        assert!(outside.exists());
        assert!(matches!(s.delete("inconnu"), Err(Error::NotFound(_))));
        s.delete(&i.id).unwrap();
        assert!(s.list().is_empty());
        assert!(!s.root().join(&i.id).exists());
        assert!(s.game_dir("../x").is_err());
    }

    #[test]
    fn mod_count_is_live() {
        let (_t, s) = store();
        let i = s.create("Mods", "1.21.1", spec(), 2048).unwrap();
        assert_eq!(s.mod_count(&i.id).unwrap(), 0);
        let mods = s.game_dir(&i.id).unwrap().join("mods");
        fs::create_dir_all(&mods).unwrap();
        for f in ["a.jar", "b.JAR", "c.txt", "d.jar.disabled"] {
            fs::write(mods.join(f), b"x").unwrap();
        }
        fs::create_dir(mods.join("sous.jar")).unwrap();
        assert_eq!(s.mod_count(&i.id).unwrap(), 2);
        assert_eq!(s.get(&i.id).unwrap().mod_count, 2);
        assert_eq!(s.list()[0].mod_count, 2);
    }

    #[test]
    fn update_ram_bounds() {
        let (_t, s) = store();
        let i = s.create("Ram", "1.21.1", spec(), 2048).unwrap();
        assert_eq!(s.update_ram(&i.id, 8192).unwrap().ram_mb, 8192);
        assert_eq!(s.get(&i.id).unwrap().ram_mb, 8192);
        assert!(s.update_ram(&i.id, 511).is_err());
        assert!(s.update_ram(&i.id, 65537).is_err());
        assert!(s.update_ram(&i.id, 512).is_ok());
        assert!(s.update_ram(&i.id, 65536).is_ok());
        assert!(matches!(s.update_ram("nope", 1024), Err(Error::NotFound(_))));
        assert_eq!(s.get(&i.id).unwrap().ram_mb, 65536);
    }

    #[test]
    fn ram_par_defaut_suit_la_valeur_globale() {
        let d = tempfile::tempdir().unwrap();
        let s = InstanceStore::new(d.path().to_path_buf());
        let i = s
            .create("Défaut", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, RAM_DEFAULT)
            .unwrap();
        assert_eq!(i.ram_mb, RAM_DEFAULT);
        assert_eq!(effective_ram_mb(i.ram_mb, 10240, 0, Some(32768)), 10240);
        // Valeur propre à l'instance, puis retour au défaut.
        assert_eq!(effective_ram_mb(s.update_ram(&i.id, 6144).unwrap().ram_mb, 10240, 0, Some(32768)), 6144);
        assert_eq!(s.update(&i.id, None, Some(RAM_DEFAULT), None, None, None).unwrap().ram_mb, RAM_DEFAULT);
        assert!(s.update_ram(&i.id, 100).is_err());
    }

    #[test]
    fn ram_auto_paliers_selon_les_mods() {
        let big = Some(64 * 1024);
        assert_eq!(auto_ram_mb(0, big), 2048);
        assert_eq!(auto_ram_mb(1, big), 4096);
        assert_eq!(auto_ram_mb(50, big), 4096);
        assert_eq!(auto_ram_mb(99, big), 4096);
        assert_eq!(auto_ram_mb(100, big), 6144);
        assert_eq!(auto_ram_mb(150, big), 6144);
        assert_eq!(auto_ram_mb(249, big), 6144);
        assert_eq!(auto_ram_mb(250, big), 8192);
        assert_eq!(auto_ram_mb(400, big), 8192);
    }

    #[test]
    fn ram_auto_plafonnee_par_le_pc() {
        // RAM physique moins 4 Go.
        assert_eq!(auto_ram_mb(400, Some(8 * 1024)), 4096);
        assert_eq!(auto_ram_mb(400, Some(12 * 1024)), 8192);
        assert_eq!(auto_ram_mb(150, Some(16 * 1024)), 6144);
        assert_eq!(auto_ram_mb(50, Some(6 * 1024)), 2048);
        // Plancher 1 Go : un PC de 4 Go ou moins ne descend pas plus bas, même sans aucun mod.
        assert_eq!(auto_ram_mb(0, Some(4 * 1024)), 1024);
        assert_eq!(auto_ram_mb(400, Some(5 * 1024)), 1024);
        assert_eq!(auto_ram_mb(400, Some(2 * 1024)), 1024);
        assert_eq!(auto_ram_mb(400, Some(0)), 1024);
        // RAM inconnue : pas de plafond.
        assert_eq!(auto_ram_mb(400, None), 8192);
        assert_eq!(auto_ram_mb(0, None), 2048);
    }

    #[test]
    fn ram_auto_arrondie_a_256_mo() {
        // 7,3 Go physiques : 3,3 Go de plafond, arrondis au multiple de 256 inférieur.
        let v = auto_ram_mb(400, Some(7 * 1024 + 300));
        assert_eq!(v % 256, 0);
        assert_eq!(v, 3328);
        for p in (0..40_000u64).step_by(137) {
            for m in [0, 1, 120, 300] {
                let v = auto_ram_mb(m, Some(p));
                assert!(v.is_multiple_of(256) && (1024..=8192).contains(&v), "{m} mods, {p} Mo : {v}");
            }
        }
    }

    #[test]
    fn serveur_hearth_cede_de_la_ram_au_client_de_l_hote() {
        // 16 Go, client 8 Go : le serveur ne garde que 16 - 8 - 3 = 5 Go (jamais 8 + 8 sur 16).
        assert_eq!(hearth_server_ram_mb(8192, 8192, Some(16384)), 5120);
        // Gros PC : borné à 8 Go.
        assert_eq!(hearth_server_ram_mb(12288, 8192, Some(65536)), 8192);
        // Petit PC : plancher 1 Go ; RAM illisible : pas de réduction, mais borné 1 à 8 Go.
        assert_eq!(hearth_server_ram_mb(4096, 4096, Some(8192)), 1024);
        assert_eq!(hearth_server_ram_mb(16384, 16384, None), 8192);
        assert_eq!(hearth_server_ram_mb(512, 512, None), 1024);
    }

    #[test]
    fn ram_effective_instance_puis_global_puis_auto() {
        let p = Some(32 * 1024);
        // L'instance gagne, puis le réglage global manuel ; global « Automatique » : calcul sur les mods.
        assert_eq!(effective_ram_mb(3072, 10240, 300, p), 3072);
        assert_eq!(effective_ram_mb(RAM_DEFAULT, 10240, 300, p), 10240);
        assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 300, p), 8192);
        assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 0, p), 2048);
        assert_eq!(effective_ram_mb(RAM_DEFAULT, RAM_AUTO, 300, Some(8 * 1024)), 4096);
        assert_eq!(effective_ram_mb(2048, RAM_AUTO, 300, p), 2048);
    }

    #[test]
    fn update_fields() {
        let (_t, s) = store();
        let i = s.create("Avant", "1.21.1", spec(), 2048).unwrap();
        let u = s
            .update(
                &i.id,
                Some("  Après "),
                Some(4096),
                Some(" /opt/java/bin/java "),
                Some(" -Xss1M  -Dfoo=bar "),
                None,
            )
            .unwrap();
        assert_eq!((u.name.as_str(), u.ram_mb, u.id.as_str()), ("Après", 4096, i.id.as_str()));
        assert_eq!(u.java_path.as_deref(), Some("/opt/java/bin/java"));
        assert_eq!(split_jvm_args(&u.jvm_args), vec!["-Xss1M", "-Dfoo=bar"]);
        assert_eq!(s.get(&i.id).unwrap(), u);
        // Champs absents : inchangés ; chaîne vide : effacé.
        let u2 = s.update(&i.id, None, None, Some(""), None, None).unwrap();
        let w = s.update(&i.id, None, None, None, None, Some("  gamemoderun  mangohud ")).unwrap();
        assert_eq!(w.wrapper, "gamemoderun  mangohud");
        assert_eq!(s.update(&i.id, None, None, None, None, Some("")).unwrap().wrapper, "");
        assert_eq!(u2.java_path, None);
        assert_eq!(u2.name, "Après");
        assert_eq!(u2.jvm_args, "-Xss1M  -Dfoo=bar");
    }

    #[test]
    fn update_rejects_invalid_without_writing() {
        let (_t, s) = store();
        let i = s.create("Stable", "1.21.1", spec(), 2048).unwrap();
        assert!(matches!(s.update(&i.id, Some("a/b"), None, None, None, None), Err(Error::Invalid(_))));
        assert!(matches!(s.update(&i.id, Some(""), None, None, None, None), Err(Error::Invalid(_))));
        // Nom valide mais RAM invalide : rien ne doit être écrit.
        assert!(s.update(&i.id, Some("Autre"), Some(100), None, None, None).is_err());
        assert!(s
            .update(
                &i.id,
                None,
                None,
                None,
                Some(
                    "-Da
b"
                ),
                None
            )
            .is_err());
        assert!(s.update(&i.id, None, None, None, None, Some("prime-run\u{7}")).is_err());
        assert!(s.update(&i.id, None, None, None, Some(&"x".repeat(3000)), None).is_err());
        assert!(s.update(&i.id, None, None, Some("a b"), None, None).is_err());
        assert_eq!(s.get(&i.id).unwrap(), i);
        assert!(matches!(s.update("nope", Some("x"), None, None, None, None), Err(Error::NotFound(_))));
    }

    #[test]
    fn legacy_instance_json_still_loads() {
        let (_t, s) = store();
        let dir = s.root().join("vieux");
        fs::create_dir_all(dir.join(GAME_DIR)).unwrap();
        fs::write(
            dir.join(META_FILE),
            br#"{"id":"vieux","name":"Vieux","minecraft":"1.20.1","loader":{"loader":"fabric","version":"0.15"},"ram_mb":3072,"mod_count":0,"created_at":5}"#,
        )
        .unwrap();
        let i = s.get("vieux").unwrap();
        assert_eq!((i.java_path, i.jvm_args.as_str(), i.ram_mb), (None, "", 3072));
        assert_eq!(i.art, None);
        assert_eq!(i.pack, None);
        assert_eq!(s.update("vieux", None, None, None, Some("-Xmx1G"), None).unwrap().jvm_args, "-Xmx1G");
    }

    #[test]
    fn set_pack_persists_and_survives_other_writes() {
        let (_t, s) = store();
        let i = s.create("Pack", "1.21.1", spec(), 2048).unwrap();
        assert_eq!(i.pack, None);
        let pack = PackOrigin { source: "modrinth".into(), project_id: "PROJ".into(), version_id: "VER".into() };
        assert_eq!(s.set_pack(&i.id, Some(pack.clone())).unwrap().pack, Some(pack.clone()));
        // Les écritures voisines de instance.json ne perdent pas l'origine.
        s.update_ram(&i.id, 4096).unwrap();
        s.update(&i.id, Some("Renommé"), None, None, None, None).unwrap();
        let art = InstanceArt {
            source: "modrinth".into(),
            project_id: "PROJ".into(),
            title: "T".into(),
            author: "a".into(),
            summary: "s".into(),
            color: None,
            icon: None,
            screenshots: vec![],
            page_url: None,
        };
        s.set_art(&i.id, Some(art)).unwrap();
        // Relecture sur le disque.
        let raw = fs::read_to_string(s.root().join(&i.id).join(META_FILE)).unwrap();
        assert!(raw.contains("\"project_id\": \"PROJ\"") && raw.contains("\"version_id\": \"VER\""), "{raw}");
        let again = s.get(&i.id).unwrap();
        assert_eq!((again.pack.clone(), again.ram_mb), (Some(pack), 4096));
        assert_eq!(s.set_pack(&i.id, None).unwrap().pack, None);
        assert!(matches!(s.set_pack("nope", None), Err(Error::NotFound(_))));
    }

    #[test]
    fn art_roundtrip_and_delete_removes_art_dir() {
        let (_t, s) = store();
        let i = s.create("Art", "1.21.1", spec(), 2048).unwrap();
        assert_eq!(i.art, None);
        let art = InstanceArt {
            source: "modrinth".into(),
            project_id: "P".into(),
            title: "T".into(),
            author: "a".into(),
            summary: "s".into(),
            color: Some("#aabbcc".into()),
            icon: Some("icon.png".into()),
            screenshots: vec!["shot-1.png".into()],
            page_url: None,
        };
        let u = s.set_art(&i.id, Some(art.clone())).unwrap();
        assert_eq!(u.art, Some(art.clone()));
        assert_eq!(s.get(&i.id).unwrap().art, Some(art));
        let dir = s.art_dir(&i.id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("icon.png"), b"x").unwrap();
        s.delete(&i.id).unwrap();
        assert!(!dir.exists());
        assert!(s.art_dir("../x").is_err());
    }

    #[test]
    fn atomic_write() {
        let (_t, s) = store();
        let i = s.create("Atomique", "1.21.1", spec(), 2048).unwrap();
        let dir = s.root().join(&i.id);
        // Un tmp périmé (crash précédent) ne perturbe ni la lecture ni l'écriture suivante.
        fs::write(dir.join(META_TMP), b"garbage").unwrap();
        assert_eq!(s.get(&i.id).unwrap(), i);
        s.update_ram(&i.id, 4096).unwrap();
        assert!(!dir.join(META_TMP).exists());
        let v: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(META_FILE)).unwrap()).unwrap();
        assert_eq!(v["ram_mb"], 4096);
        assert_eq!(v["kind"], "own");
        assert!(v["created_at"].as_i64().unwrap() > 0);
        assert_eq!(v["loader"]["loader"], "neoforge");
    }

    fn sp(s: &str, esc: bool) -> Vec<String> {
        split_args_shell(s, esc).unwrap()
    }

    #[test]
    fn split_args_basics() {
        assert!(sp("", true).is_empty());
        assert!(sp("   ", true).is_empty());
        assert_eq!(sp("-Xmx2G  -XX:+UseG1GC", true), vec!["-Xmx2G", "-XX:+UseG1GC"]);
        assert_eq!(sp("-Dk=\"a b\"", true), vec!["-Dk=a b"]);
        assert_eq!(sp("'a b' c", true), vec!["a b", "c"]);
        assert_eq!(sp("\"\"", true), vec![""]);
        assert_eq!(sp("-Dk=''", true), vec!["-Dk="]);
        assert_eq!(sp("a\"b c\"d", true), vec!["ab cd"]);
        assert_eq!(sp("'say \"hi\"'", true), vec!["say \"hi\""]);
    }

    #[test]
    fn split_args_windows_path_with_spaces() {
        let v = sp("-javaagent:\"C:\\Users\\Jean Dupont\\agent.jar\" -Xss1M", false);
        assert_eq!(v, vec!["-javaagent:C:\\Users\\Jean Dupont\\agent.jar", "-Xss1M"]);
    }

    #[test]
    fn split_args_backslashes() {
        assert_eq!(sp("a\\ b", true), vec!["a b"]);
        assert_eq!(sp("a\\ b", false), vec!["a\\", "b"]);
        assert_eq!(sp("\"a\\\"b\"", true), vec!["a\"b"]);
        assert_eq!(sp("\"a\\nb\"", true), vec!["a\\nb"]);
        assert!(split_args_shell("a\\", true).is_err());
    }

    #[test]
    fn split_args_unclosed_is_error_and_split_jvm_args_falls_back() {
        assert!(split_args_shell("-Dx=\"abc", true).is_err());
        assert!(split_args_shell("'abc", false).is_err());
        assert_eq!(split_jvm_args("-Dx=\"abc def"), vec!["-Dx=\"abc", "def"]);
    }

    #[test]
    fn split_wrapper_with_quoted_path() {
        assert_eq!(sp("gamemoderun \"/opt/my tools/x\"", true), vec!["gamemoderun", "/opt/my tools/x"]);
    }

    #[test]
    fn validate_rejects_unclosed_quote() {
        assert!(validate_jvm_args("-Dk=\"a b").is_err());
        assert!(validate_wrapper("gamemoderun \"x").is_err());
        assert_eq!(validate_jvm_args(" -javaagent:\"/tmp/a b/x.jar\" ").unwrap(), "-javaagent:\"/tmp/a b/x.jar\"");
        assert!(validate_wrapper("gamemoderun 'my tool'").is_ok());
        let (_t, s) = store();
        let i = s.create("A", "1.21.1", spec(), 2048).unwrap();
        let e = s.update(&i.id, None, None, None, Some("-Dk=\"a"), None).unwrap_err();
        assert!(e.to_string().contains("guillemet non fermé"), "{e}");
    }

    #[test]
    fn ancienne_valeur_mal_fermee_renvoyee_telle_quelle_ne_bloque_pas_l_enregistrement() {
        let (_t, s) = store();
        let i = s.create("A", "1.21.1", spec(), 2048).unwrap();
        let mut stored = s.read_meta(&i.id).unwrap();
        stored.instance.jvm_args = "-Dname=O'Brien".into();
        stored.instance.wrapper = "gamemoderun \"x".into();
        s.write_meta(&i.id, &stored).unwrap();
        // Même valeur renvoyée avec un autre champ : accepté, la valeur est conservée.
        let u = s.update(&i.id, Some("B"), None, None, Some("-Dname=O'Brien"), Some("gamemoderun \"x")).unwrap();
        assert_eq!(
            (u.name.as_str(), u.jvm_args.as_str(), u.wrapper.as_str()),
            ("B", "-Dname=O'Brien", "gamemoderun \"x")
        );
        // Une autre valeur mal fermée reste refusée.
        assert!(s.update(&i.id, None, None, None, Some("-Dk=\"a"), None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn real_process_receives_quoted_args_as_single_argument() {
        // Faux `java` : écrit un argument par ligne, puis on vérifie ce que le processus a réellement reçu.
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("args.txt");
        let args = split_jvm_args("-javaagent:\"/tmp/a b/agent.jar\" -Dk='x y'");
        let st = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'", out.display()))
            .arg("fake-java")
            .args(&args)
            .status()
            .unwrap();
        assert!(st.success());
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "-javaagent:/tmp/a b/agent.jar\n-Dk=x y\n");
    }
}

/// Arguments JVM par défaut hors Windows (Linux, macOS) : G1 réglé pour des pauses courtes. Le tas n'est pas réservé d'emblée
/// (pas de `-Xms` égal à la mémoire de l'instance) : mesuré le 2026-12-01, un pack léger utilise 0,35 Go sur 4 Go réservés,
/// ATM10 3,2 Go sur 8. Le tas grandit selon le besoin et revient au système au repos ([`idle_heap_release_args`]). Ils
/// précèdent `jvm_args` de l'instance (`user`) ; un ramasse-miettes choisi par l'utilisateur retire les réglages G1 (la
/// JVM refuse d'en avoir deux). Windows : aucun (inchangé).
pub fn default_jvm_args(windows: bool, java_major: Option<u32>, user: &[String]) -> Vec<String> {
    if windows {
        return Vec::new();
    }
    let user_gc = user.iter().any(|a| a.starts_with("-XX:+Use") && a.ends_with("GC"));
    let mut a = Vec::new();
    if !user_gc {
        a.extend(["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=130"].map(String::from));
        a.extend(idle_heap_release_args(java_major));
    }
    a.push("-XX:+DisableExplicitGC".into());
    a
}

/// G1 rend au système la mémoire inutilisée quand aucun nettoyage n'a eu lieu depuis une minute (jeu ou serveur au
/// repos). `G1PeriodicGCInterval` n'existe qu'à partir de Java 12 et une option inconnue empêche Java 8 de démarrer :
/// rien quand la version est inconnue ou plus ancienne.
pub fn idle_heap_release_args(java_major: Option<u32>) -> Vec<String> {
    match java_major {
        Some(m) if m >= 12 => vec!["-XX:G1PeriodicGCInterval=60000".into()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod default_jvm_args_tests {
    use super::*;

    #[test]
    fn windows_untouched_and_linux_heap_not_reserved() {
        assert!(default_jvm_args(true, Some(21), &[]).is_empty());
        let l = default_jvm_args(false, Some(21), &[]);
        assert!(!l.iter().any(|a| a.starts_with("-Xms") || a.starts_with("-Xmx")), "{l:?}");
        assert!(l.contains(&"-XX:+UseG1GC".to_string()));
        assert!(l.contains(&"-XX:G1PeriodicGCInterval=60000".to_string()));
    }

    #[test]
    fn idle_release_only_from_java_12() {
        assert!(idle_heap_release_args(None).is_empty());
        assert!(idle_heap_release_args(Some(8)).is_empty());
        assert!(idle_heap_release_args(Some(11)).is_empty());
        assert_eq!(idle_heap_release_args(Some(12)), vec!["-XX:G1PeriodicGCInterval=60000"]);
        // Java 8 (Minecraft 1.12) : l'option l'empêcherait de démarrer.
        assert!(!default_jvm_args(false, Some(8), &[]).iter().any(|a| a.contains("Periodic")));
    }

    #[test]
    fn user_heap_and_gc_win() {
        // `-Xms4096M ... -Xmx2G` ferait refuser le démarrage à la JVM ; idem pour deux ramasse-miettes.
        let l = default_jvm_args(false, Some(21), &split_jvm_args("-Xmx2G -XX:+UseZGC"));
        assert!(!l.iter().any(|a| a.starts_with("-Xms")));
        assert!(!l.iter().any(|a| a.contains("G1") || a.contains("MaxGCPause")));
        let l = default_jvm_args(false, Some(21), &split_jvm_args("-XX:+UseG1GC"));
        assert!(!l.contains(&"-XX:+UseG1GC".to_string()));
    }
}
