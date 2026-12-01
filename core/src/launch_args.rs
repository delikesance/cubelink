//! Tâche I2 : construction de la ligne de commande Java d'une instance.
//!
//! Gère le format moderne (`arguments.jvm` / `arguments.game` avec règles) et l'ancien
//! (`minecraftArguments`). Les arguments sont renvoyés en tableau : aucun shell n'est impliqué.
//! Le jeton d'accès n'apparaît jamais dans un `Debug` (arguments sensibles masqués).

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

use serde_json::Value;

use crate::loader::fabric::MergedVersion;
use crate::mojang::libraries::{classpath, resolve, Arch, Os};
use crate::mojang::versions::VersionJson;
use crate::types::{Error, Profile, Result};

/// Jeton factice transmis au jeu pour un profil hors ligne.
pub const OFFLINE_TOKEN: &str = "0";
const MASK: &str = "<masqué>";

/// JSON de version à lancer : vanilla ou profil loader déjà fusionné.
#[derive(Debug, Clone)]
pub enum LaunchVersion {
    Vanilla(VersionJson),
    Merged(MergedVersion),
}

pub struct LaunchSpec {
    pub java_path: PathBuf,
    pub game_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub libs_dir: PathBuf,
    pub natives_dir: PathBuf,
    pub client_jar: PathBuf,
    pub version: LaunchVersion,
    pub profile: Profile,
    /// Jeton d'accès Minecraft (profil en ligne). Ignoré pour un profil hors ligne.
    pub access_token: Option<String>,
    /// `release`, `snapshot`… (variable `${version_type}`).
    pub version_type: String,
    pub ram_mb: u32,
    pub os: Os,
    pub arch: Arch,
    pub launcher_name: String,
    pub launcher_version: String,
    pub extra_jvm_args: Vec<String>,
    /// Connexion automatique à un serveur (hôte, port) au démarrage du jeu (tunnel P2P : `127.0.0.1:port`).
    pub join_server: Option<(String, u16)>,
    /// Ouvre directement ce monde solo (`--quickPlaySingleplayer`, Minecraft >= 1.20) : outil de test réel uniquement.
    pub quick_play_world: Option<String>,
}

/// Minecraft gère `--quickPlayMultiplayer` à partir de 1.20 (les versions « 26.x » et les snapshots récents aussi).
/// Seule une version `1.N` avec N < 20 reconnue dans l'identifiant utilise l'ancien `--server`/`--port`.
/// L'identifiant peut être celui d'un profil de loader (`fabric-loader-0.16.5-1.21.1`, `1.20.1-forge-47.2.0`).
pub fn supports_quick_play(version_id: &str) -> bool {
    let first = version_id
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map(|t| t.trim_matches('.'))
        .find(|t| t.starts_with("1.") && t.len() > 2);
    match first.and_then(|t| t.split('.').nth(1)).and_then(|m| m.parse::<u32>().ok()) {
        Some(minor) => minor >= 20,
        None => true,
    }
}

impl fmt::Debug for LaunchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchSpec")
            .field("java_path", &self.java_path)
            .field("game_dir", &self.game_dir)
            .field("profile", &self.profile)
            .field("access_token", &self.access_token.as_ref().map(|_| MASK))
            .field("ram_mb", &self.ram_mb)
            .field("os", &self.os)
            .field("arch", &self.arch)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Windows : le processus est créé avec la consigne « première fenêtre cachée » (`STARTUPINFO`, `SW_HIDE`), que
    /// GLFW applique à son premier affichage. Réservé au jeu intégré à la fenêtre du launcher, qui affiche lui-même
    /// la fenêtre une fois posée : partout ailleurs ce serait un jeu invisible. Sans effet hors Windows.
    pub hide_first_window: bool,
    /// Indices des arguments contenant une valeur sensible.
    sensitive: Vec<usize>,
}

impl LaunchCommand {
    /// Commande quelconque, sans valeur sensible (outils, tests).
    pub fn new(program: PathBuf, args: Vec<String>, cwd: PathBuf) -> Self {
        Self { program, args, cwd, hide_first_window: false, sensitive: Vec::new() }
    }

    /// Arguments avec les valeurs sensibles masquées (sûr pour un journal).
    pub fn redacted_args(&self) -> Vec<String> {
        self.args
            .iter()
            .enumerate()
            .map(|(i, a)| if self.sensitive.contains(&i) { MASK.to_string() } else { a.clone() })
            .collect()
    }
}

impl fmt::Debug for LaunchCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchCommand")
            .field("program", &self.program)
            .field("args", &self.redacted_args())
            .field("cwd", &self.cwd)
            .finish()
    }
}

/// Vue normalisée des deux formats.
struct Norm<'a> {
    id: &'a str,
    main_class: &'a str,
    asset_id: &'a str,
    libraries: &'a [Value],
    jvm: Vec<Value>,
    game: Vec<Value>,
    legacy: Option<&'a str>,
}

fn arr(v: &Option<Value>, key: &str) -> Vec<Value> {
    v.as_ref().and_then(|a| a.get(key)).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn normalize(v: &LaunchVersion) -> Result<Norm<'_>> {
    match v {
        LaunchVersion::Vanilla(j) => {
            if j.arguments.is_none() && j.minecraft_arguments.is_none() {
                return Err(Error::Invalid("JSON de version sans `arguments` ni `minecraftArguments`".into()));
            }
            let modern = j.arguments.is_some();
            Ok(Norm {
                id: &j.id,
                main_class: &j.main_class,
                asset_id: &j.asset_index.id,
                libraries: &j.libraries,
                jvm: arr(&j.arguments, "jvm"),
                game: arr(&j.arguments, "game"),
                legacy: if modern { None } else { j.minecraft_arguments.as_deref() },
            })
        }
        LaunchVersion::Merged(m) => {
            let legacy = m.game_args.is_empty() && m.jvm_args.is_empty();
            if legacy && m.minecraft_arguments.is_none() {
                return Err(Error::Invalid("profil fusionné sans arguments".into()));
            }
            Ok(Norm {
                id: &m.id,
                main_class: &m.main_class,
                asset_id: &m.asset_index.id,
                libraries: &m.libraries,
                jvm: m.jvm_args.clone(),
                game: m.game_args.clone(),
                legacy: if legacy { m.minecraft_arguments.as_deref() } else { None },
            })
        }
    }
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(format!("arguments : {}", msg.into()))
}

fn rule_applies(rule: &Value, os: Os, arch: Arch) -> bool {
    // Aucune fonctionnalité optionnelle (démo, résolution…) n'est active.
    if let Some(f) = rule.get("features").and_then(Value::as_object) {
        if f.values().any(|v| v.as_bool() != Some(false)) {
            return false;
        }
    }
    let Some(o) = rule.get("os") else { return true };
    if let Some(n) = o.get("name").and_then(Value::as_str) {
        if n != os.mojang_name() {
            return false;
        }
    }
    if let Some(a) = o.get("arch").and_then(Value::as_str) {
        let ok = match a {
            "x86" | "i386" | "i686" => arch == Arch::X86,
            "x86_64" | "amd64" => arch == Arch::X86_64,
            "arm64" | "aarch64" => arch == Arch::Arm64,
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn rules_allow(rules: &Value, os: Os, arch: Arch) -> Result<bool> {
    let rules = rules.as_array().ok_or_else(|| invalid("`rules` n'est pas un tableau"))?;
    if rules.is_empty() {
        return Ok(true);
    }
    let mut allowed = false;
    for r in rules {
        let value = match r.get("action").and_then(Value::as_str) {
            Some("allow") => true,
            Some("deny") => false,
            _ => return Err(invalid("règle sans action valide")),
        };
        if rule_applies(r, os, arch) {
            allowed = value;
        }
    }
    Ok(allowed)
}

/// Déplie les éléments (chaîne ou `{rules, value}`) en gabarits de chaînes non substituées.
fn expand(items: &[Value], os: Os, arch: Arch) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::String(s) => out.push(s.clone()),
            Value::Object(o) => {
                if let Some(r) = o.get("rules") {
                    if !rules_allow(r, os, arch)? {
                        continue;
                    }
                }
                match o.get("value") {
                    Some(Value::String(s)) => out.push(s.clone()),
                    Some(Value::Array(a)) => {
                        for v in a {
                            out.push(v.as_str().ok_or_else(|| invalid("valeur non textuelle"))?.to_string());
                        }
                    }
                    _ => return Err(invalid("élément conditionnel sans `value`")),
                }
            }
            _ => return Err(invalid("élément d'argument inattendu")),
        }
    }
    Ok(out)
}

fn is_secret(name: &str) -> bool {
    matches!(name, "auth_access_token" | "auth_session")
}

/// Remplace chaque `${nom}` ; nom inconnu -> `Error::Invalid` contenant le nom.
fn substitute(tpl: &str, vars: &HashMap<&'static str, String>, secret: &mut bool) -> Result<String> {
    let mut out = String::with_capacity(tpl.len());
    let mut rest = tpl;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find('}').ok_or_else(|| invalid(format!("variable non terminée dans « {tpl} »")))?;
        let name = &after[..end];
        let val = vars.get(name).ok_or_else(|| Error::Invalid(format!("variable inconnue ${{{name}}}")))?;
        if is_secret(name) {
            *secret = true;
        }
        out.push_str(val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn s(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

fn base_vars(
    spec: &LaunchSpec,
    norm: &Norm<'_>,
    (name, uuid, user_type): (&String, &String, &str),
    token: String,
    cp: &[String],
    sep: &str,
) -> HashMap<&'static str, String> {
    let mut vars: HashMap<&'static str, String> = HashMap::new();
    for (k, v) in [
        ("auth_player_name", name.clone()),
        ("auth_uuid", uuid.clone()),
        ("auth_access_token", token.clone()),
        ("auth_session", token),
        ("auth_xuid", "0".into()),
        ("clientid", "0".into()),
        ("user_type", user_type.into()),
        ("user_properties", "{}".into()),
        ("version_name", norm.id.to_string()),
        ("version_type", spec.version_type.clone()),
        ("game_directory", s(&spec.game_dir)),
        ("assets_root", s(&spec.assets_dir)),
        ("game_assets", s(&spec.assets_dir)),
        ("assets_index_name", norm.asset_id.to_string()),
        ("natives_directory", s(&spec.natives_dir)),
        ("library_directory", s(&spec.libs_dir)),
        ("launcher_name", spec.launcher_name.clone()),
        ("launcher_version", spec.launcher_version.clone()),
        ("classpath", cp.join(sep)),
        ("classpath_separator", sep.into()),
    ] {
        vars.insert(k, v);
    }

    vars
}

/// Gabarits JVM, avec les arguments que le format légacy ne fournit pas.
fn jvm_templates(spec: &LaunchSpec, norm: &Norm<'_>) -> Result<Vec<String>> {
    let mut jvm_tpl = if norm.legacy.is_some() { Vec::new() } else { expand(&norm.jvm, spec.os, spec.arch)? };
    if !jvm_tpl.iter().any(|a| a.starts_with("-Djava.library.path=")) {
        jvm_tpl.insert(0, "-Djava.library.path=${natives_directory}".into());
    }
    if norm.legacy.is_some() {
        jvm_tpl.push("-Dminecraft.launcher.brand=${launcher_name}".into());
        jvm_tpl.push("-Dminecraft.launcher.version=${launcher_version}".into());
    }
    if !jvm_tpl.iter().any(|a| a == "-cp" || a == "-classpath") {
        jvm_tpl.push("-cp".into());
        jvm_tpl.push("${classpath}".into());
    }

    Ok(jvm_tpl)
}

/// Arguments de connexion directe à un serveur et de lancement d'un monde.
fn push_join_args(args: &mut Vec<String>, spec: &LaunchSpec, version_id: &str) {
    if let Some((host, port)) = &spec.join_server {
        if supports_quick_play(version_id) {
            args.push("--quickPlayMultiplayer".into());
            args.push(format!("{host}:{port}"));
        } else {
            args.extend(["--server".to_string(), host.clone(), "--port".to_string(), port.to_string()]);
        }
    }

    if let Some(world) = &spec.quick_play_world {
        if supports_quick_play(version_id) {
            args.extend(["--quickPlaySingleplayer".to_string(), world.clone()]);
        }
    }
}

pub fn build_command(spec: &LaunchSpec) -> Result<LaunchCommand> {
    if spec.ram_mb == 0 {
        return Err(Error::Invalid("mémoire vive nulle".into()));
    }
    let norm = normalize(&spec.version)?;

    let (name, uuid, user_type) = match &spec.profile {
        Profile::Online { name, uuid } => (name, uuid, "msa"),
        Profile::Offline { name, uuid } => (name, uuid, "legacy"),
    };
    let token = match &spec.profile {
        Profile::Offline { .. } => OFFLINE_TOKEN.to_string(),
        Profile::Online { .. } => spec
            .access_token
            .clone()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| Error::Auth("jeton d'accès manquant pour un profil en ligne".into()))?,
    };

    let libs = resolve(norm.libraries, spec.os, spec.arch)?;
    let mut cp: Vec<String> = classpath(&libs, &spec.libs_dir).iter().map(|p| s(p)).collect();
    cp.push(s(&spec.client_jar));
    let sep = if spec.os == Os::Windows { ";" } else { ":" };

    let vars = base_vars(spec, &norm, (name, uuid, user_type), token, &cp, sep);

    let jvm_tpl = jvm_templates(spec, &norm)?;

    let game_tpl: Vec<String> = match norm.legacy {
        Some(l) => l.split_whitespace().map(str::to_string).collect(),
        None => expand(&norm.game, spec.os, spec.arch)?,
    };

    let mut args: Vec<String> = vec![format!("-Xms{}M", spec.ram_mb.min(512)), format!("-Xmx{}M", spec.ram_mb)];
    args.extend(spec.extra_jvm_args.iter().cloned());
    let mut sensitive = Vec::new();
    // Côté JVM, `${version_name}` désigne le jar client posé sur le classpath (ex. `-DignoreList=...,${version_name}.jar`
    // de Forge/NeoForge) : c'est le nom du jar vanilla parent, pas l'id du profil du loader. Sinon le jar vanilla n'est
    // pas ignoré par BootstrapLauncher et devient un module automatique en doublon du client patché
    // (« Modules minecraft and _1._21._1 export package net.minecraft.client »). Côté jeu, `--version` garde l'id du profil.
    let mut jvm_vars = vars.clone();
    if let Some(stem) = spec.client_jar.file_stem().and_then(|x| x.to_str()) {
        jvm_vars.insert("version_name", stem.to_string());
    }
    let mut push = |args: &mut Vec<String>, tpl: &str, vars: &HashMap<&'static str, String>| -> Result<()> {
        let mut secret = false;
        let v = substitute(tpl, vars, &mut secret)?;
        if secret {
            sensitive.push(args.len());
        }
        args.push(v);
        Ok(())
    };
    for t in &jvm_tpl {
        push(&mut args, t, &jvm_vars)?;
    }
    args.push(norm.main_class.to_string());
    for t in &game_tpl {
        push(&mut args, t, &vars)?;
    }
    push_join_args(&mut args, spec, norm.id);

    Ok(LaunchCommand {
        program: spec.java_path.clone(),
        args,
        cwd: spec.game_dir.clone(),
        hide_first_window: false,
        sensitive,
    })
}

#[cfg(test)]
mod tests;
