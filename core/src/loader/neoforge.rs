//! Tâche L1 : installation du loader NeoForge.
//!
//! Flux : `list_versions` -> `download_installer` -> `parse_installer` -> `install_libraries` ->
//! `run_processors` (Java injectable) -> `write_version_json` -> `merge_with_vanilla`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::loader::fabric::{InstalledProfile, LoaderVersion, MergedVersion};
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::{sha1_hex, VersionJson};
use crate::types::{Error, Result};

pub const DEFAULT_MAVEN_URL: &str = "https://maven.neoforged.net";

/// Taille maximale d'une entrée lue ou extraite de l'installeur.
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Taille maximale des JSON de l'installeur.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;

// ---------------------------------------------------------------------------------------------
// Versions et téléchargement
// ---------------------------------------------------------------------------------------------

/// Préfixe NeoForge d'une version Minecraft : `1.21.1` -> `21.1.`, `1.21` -> `21.0.`.
pub fn version_prefix(minecraft: &str) -> Result<String> {
    let parts: Vec<&str> = minecraft.split('.').collect();
    let ok = (2..=3).contains(&parts.len())
        && parts[0] == "1"
        && parts[1..].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return Err(Error::Invalid(format!("version Minecraft non prise en charge par NeoForge « {minecraft} »")));
    }
    let minor = parts.get(2).copied().unwrap_or("0");
    Ok(format!("{}.{}.", parts[1], minor))
}

fn sort_key(v: &str) -> Vec<u64> {
    v.split('-').next().unwrap_or("").split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
}

/// Filtre (par préfixe) et trie, de la plus récente à la plus ancienne. Stable = sans suffixe (`-beta`…).
pub fn filter_versions(all: &[String], minecraft: &str) -> Result<Vec<LoaderVersion>> {
    let prefix = version_prefix(minecraft)?;
    let mut out: Vec<LoaderVersion> = all
        .iter()
        .filter(|v| v.starts_with(&prefix))
        .map(|v| LoaderVersion { version: v.clone(), stable: !v.contains('-') })
        .collect();
    out.sort_by(|a, b| sort_key(&b.version).cmp(&sort_key(&a.version)).then(b.stable.cmp(&a.stable)));
    Ok(out)
}

fn check_version_chars(version: &str) -> Result<()> {
    if version.is_empty()
        || !version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_'))
    {
        return Err(Error::Invalid(format!("version NeoForge invalide « {version} »")));
    }
    Ok(())
}

pub struct NeoForgeClient {
    http: reqwest::Client,
    maven_url: String,
}

impl Default for NeoForgeClient {
    fn default() -> Self {
        Self::new()
    }
}

impl NeoForgeClient {
    pub fn new() -> Self {
        Self::with_maven_url(DEFAULT_MAVEN_URL)
    }

    /// `url` : base du Maven (ex. `https://maven.neoforged.net`).
    pub fn with_maven_url(url: impl Into<String>) -> Self {
        Self { http: crate::http::client(), maven_url: url.into().trim_end_matches('/').to_string() }
    }

    async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        crate::mojang::versions::get_bytes(&self.http, url).await
    }

    /// Versions NeoForge pour `minecraft`, de la plus récente à la plus ancienne (bêtas incluses, `stable` = false).
    pub async fn list_versions(&self, minecraft: &str) -> Result<Vec<LoaderVersion>> {
        #[derive(Deserialize)]
        struct Listing {
            versions: Vec<String>,
        }
        let url = format!("{}/api/maven/versions/releases/net/neoforged/neoforge", self.maven_url);
        let bytes = self.get_bytes(&url).await?;
        let listing: Listing =
            serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("liste NeoForge invalide : {e}")))?;
        filter_versions(&listing.versions, minecraft)
    }

    /// Version stable la plus récente pour `minecraft`.
    pub async fn latest_stable(&self, minecraft: &str) -> Result<String> {
        self.list_versions(minecraft)
            .await?
            .into_iter()
            .find(|v| v.stable)
            .map(|v| v.version)
            .ok_or_else(|| Error::NotFound(format!("NeoForge stable pour Minecraft {minecraft}")))
    }

    /// Télécharge l'installeur dans `dest` (atomique) après vérification du `.sha1` publié par Maven.
    pub async fn download_installer(&self, version: &str, dest: &Path) -> Result<()> {
        check_version_chars(version)?;
        let url =
            format!("{}/releases/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar", self.maven_url);
        let bytes = self.get_bytes(&url).await?;
        let sha_text = self.get_bytes(&format!("{url}.sha1")).await?;
        let expected = String::from_utf8_lossy(&sha_text).split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = sha1_hex(&bytes);
        if expected.is_empty() || actual != expected {
            return Err(Error::Integrity { expected, actual });
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        super::write_atomic(dest, &bytes).await
    }

    /// Télécharge (ou extrait de l'installeur) les libraries de l'installeur manquantes ou invalides.
    pub async fn install_libraries(&self, profile: &InstallerProfile, libs_dir: &Path) -> Result<()> {
        for lib in &profile.libraries {
            let name = lib.get("name").and_then(Value::as_str).unwrap_or("");
            let art = lib.pointer("/downloads/artifact");
            let rel = match art.and_then(|a| a.get("path")).and_then(Value::as_str) {
                Some(p) if !p.is_empty() => p.to_string(),
                _ => maven_path(name)?,
            };
            check_rel(&rel)?;
            let sha1 = art.and_then(|a| a.get("sha1")).and_then(Value::as_str).filter(|s| !s.is_empty());
            let dest = libs_dir.join(&rel);
            if file_matches(&dest, sha1) {
                continue;
            }
            let url = art.and_then(|a| a.get("url")).and_then(Value::as_str).unwrap_or("");
            let bytes = if url.is_empty() {
                profile.read_installer_entry(&format!("maven/{rel}"))?
            } else {
                self.get_bytes(url).await?
            };
            if bytes.is_empty() {
                return Err(Error::Network(format!("fichier vide pour {name}")));
            }
            if let Some(expected) = sha1 {
                let actual = sha1_hex(&bytes);
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(Error::Integrity { expected: expected.to_lowercase(), actual });
                }
            }
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            super::write_atomic(&dest, &bytes).await?;
        }
        Ok(())
    }
}

fn check_rel(rel: &str) -> Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.split('/').any(|s| s == "..") {
        return Err(Error::Invalid(format!("chemin invalide « {rel} »")));
    }
    Ok(())
}

fn file_matches(path: &Path, sha1: Option<&str>) -> bool {
    let Ok(data) = std::fs::read(path) else { return false };
    if data.is_empty() {
        return false;
    }
    sha1.is_none_or(|e| sha1_hex(&data).eq_ignore_ascii_case(e))
}

/// Versions NeoForge (client par défaut).
pub async fn list_versions(minecraft: &str) -> Result<Vec<LoaderVersion>> {
    NeoForgeClient::new().list_versions(minecraft).await
}

/// Version stable la plus récente (client par défaut).
pub async fn latest_stable(minecraft: &str) -> Result<String> {
    NeoForgeClient::new().latest_stable(minecraft).await
}

/// Téléchargement de l'installeur (client par défaut).
pub async fn download_installer(version: &str, dest: &Path) -> Result<()> {
    NeoForgeClient::new().download_installer(version, dest).await
}

// ---------------------------------------------------------------------------------------------
// Installeur
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DataEntry {
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub server: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Processor {
    /// Absent : tous les côtés.
    #[serde(default)]
    pub sides: Option<Vec<String>>,
    /// Coordonnées Maven du jar principal.
    pub jar: String,
    #[serde(default)]
    pub classpath: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Fichier (templaté) -> sha1 attendu (entre apostrophes).
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
}

impl Processor {
    pub fn runs_on_client(&self) -> bool {
        self.sides.as_ref().is_none_or(|s| s.iter().any(|x| x == "client"))
    }
}

#[derive(Debug, Clone)]
pub struct InstallerProfile {
    pub installer_path: PathBuf,
    /// Identifiant du profil (`neoforge-21.1.77`).
    pub id: String,
    pub minecraft: String,
    pub data: BTreeMap<String, DataEntry>,
    pub processors: Vec<Processor>,
    /// Libraries de l'installeur (JSON brut).
    pub libraries: Vec<Value>,
    /// `version.json` du profil.
    pub version_json: Value,
}

impl InstallerProfile {
    fn open(&self) -> Result<zip::ZipArchive<std::fs::File>> {
        open_checked(&self.installer_path)
    }

    /// Lit une entrée de l'installeur (taille bornée, nom sûr).
    pub fn read_installer_entry(&self, name: &str) -> Result<Vec<u8>> {
        read_entry(&mut self.open()?, name, MAX_ENTRY_BYTES)
    }
}

fn open_checked(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let file = std::fs::File::open(path)?;
    let mut ar = zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("installeur illisible : {e}")))?;
    if ar.len() > MAX_ENTRIES {
        return Err(Error::Invalid("installeur : trop d'entrées".into()));
    }
    for i in 0..ar.len() {
        let entry = ar.by_index(i).map_err(|e| Error::Invalid(format!("installeur corrompu : {e}")))?;
        if entry.enclosed_name().is_none() {
            return Err(Error::Invalid(format!(
                "installeur : entrée dangereuse « {} »",
                String::from_utf8_lossy(entry.name_raw())
            )));
        }
    }
    Ok(ar)
}

fn read_entry(ar: &mut zip::ZipArchive<std::fs::File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let name = name.trim_start_matches('/');
    check_rel(name)?;
    let entry = ar.by_name(name).map_err(|_| Error::NotFound(format!("{name} dans l'installeur")))?;
    if entry.size() > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    let mut buf = Vec::new();
    entry.take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(Error::Invalid(format!("installeur : « {name} » trop volumineux")));
    }
    Ok(buf)
}

/// Lit `install_profile.json` et `version.json` du jar installeur (zip sûr, tailles bornées).
pub fn parse_installer(jar: &Path) -> Result<InstallerProfile> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        version: String,
        #[serde(default)]
        minecraft: String,
        #[serde(default)]
        json: Option<String>,
        #[serde(default)]
        data: BTreeMap<String, DataEntry>,
        #[serde(default)]
        processors: Vec<Processor>,
        #[serde(default)]
        libraries: Vec<Value>,
    }
    let mut ar = open_checked(jar)?;
    let raw: Raw = serde_json::from_slice(&read_entry(&mut ar, "install_profile.json", MAX_JSON_BYTES)?)
        .map_err(|e| Error::Invalid(format!("install_profile.json invalide : {e}")))?;
    let json_name = raw.json.as_deref().unwrap_or("/version.json").to_string();
    let version_json: Value = serde_json::from_slice(&read_entry(&mut ar, &json_name, MAX_JSON_BYTES)?)
        .map_err(|e| Error::Invalid(format!("version.json invalide : {e}")))?;
    let id = version_json.get("id").and_then(Value::as_str).unwrap_or(&raw.version).to_string();
    if id.is_empty() {
        return Err(Error::Invalid("installeur sans identifiant de version".into()));
    }
    Ok(InstallerProfile {
        installer_path: jar.to_path_buf(),
        id,
        minecraft: raw.minecraft,
        data: raw.data,
        processors: raw.processors,
        libraries: raw.libraries,
        version_json,
    })
}

/// Écrit `<versions_dir>/<id>/<id>.json` (atomique).
pub async fn write_version_json(profile: &InstallerProfile, versions_dir: &Path) -> Result<InstalledProfile> {
    let id = &profile.id;
    if id.contains(['/', '\\']) || id.contains("..") {
        return Err(Error::Invalid(format!("identifiant de profil invalide « {id} »")));
    }
    let dir = versions_dir.join(id);
    tokio::fs::create_dir_all(&dir).await?;
    let json_path = dir.join(format!("{id}.json"));
    let body = serde_json::to_vec_pretty(&profile.version_json).map_err(|e| Error::Other(e.to_string()))?;
    super::write_atomic(&json_path, &body).await?;
    Ok(InstalledProfile { id: id.clone(), json_path })
}

/// Fusion du `version.json` NeoForge avec le JSON vanilla (même résultat que Fabric/Quilt).
pub fn merge_with_vanilla(vanilla: &VersionJson, profile: &InstallerProfile) -> MergedVersion {
    crate::loader::fabric::merge_with_vanilla(vanilla, &profile.version_json)
}

// ---------------------------------------------------------------------------------------------
// Processeurs
// ---------------------------------------------------------------------------------------------

/// Contexte d'exécution des processeurs.
#[derive(Debug, Clone)]
pub struct ProcessContext {
    pub libs_dir: PathBuf,
    /// Jar client vanilla (`{MINECRAFT_JAR}`).
    pub minecraft_jar: PathBuf,
    /// Racine du launcher (`{ROOT}`).
    pub root: PathBuf,
    /// Dossier de travail : les fichiers `/data/...` de l'installeur y sont extraits.
    pub work_dir: PathBuf,
}

/// Commande Java à exécuter : `java -cp <jar>:<classpath> <Main-Class du jar> <args>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    pub jar: PathBuf,
    pub classpath: Vec<PathBuf>,
    pub args: Vec<String>,
}

/// Exécution d'un processeur, injectable (faux runner dans les tests).
pub trait ProcessRunner {
    fn run(&self, spec: &ProcessSpec) -> Result<()>;
}

/// Vrai lanceur : `java -cp … <mainClass> args`, la classe principale venant du manifeste du jar.
pub struct JavaRunner {
    pub java: PathBuf,
}

fn manifest_main_class(jar: &Path) -> Result<String> {
    let file = std::fs::File::open(jar).map_err(|e| Error::NotFound(format!("{} : {e}", jar.display())))?;
    let mut ar =
        zip::ZipArchive::new(file).map_err(|e| Error::Invalid(format!("{} illisible : {e}", jar.display())))?;
    let mut text = String::new();
    ar.by_name("META-INF/MANIFEST.MF")
        .map_err(|_| Error::Invalid(format!("{} sans manifeste", jar.display())))?
        .take(1024 * 1024)
        .read_to_string(&mut text)?;
    text.lines()
        .find_map(|l| l.strip_prefix("Main-Class:"))
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| Error::Invalid(format!("{} sans Main-Class", jar.display())))
}

impl ProcessRunner for JavaRunner {
    fn run(&self, spec: &ProcessSpec) -> Result<()> {
        let main = manifest_main_class(&spec.jar)?;
        let sep = if cfg!(windows) { ";" } else { ":" };
        let cp = std::iter::once(&spec.jar)
            .chain(spec.classpath.iter())
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(sep);
        let mut cmd = std::process::Command::new(&self.java);
        cmd.arg("-cp").arg(cp).arg(&main).args(&spec.args);
        let out = crate::java::no_window(&mut cmd)
            .output()
            .map_err(|e| Error::Other(format!("lancement de Java impossible ({}) : {e}", self.java.display())))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String =
                err.lines().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            return Err(Error::Other(format!("processeur {main} en échec ({}) : {tail}", out.status)));
        }
        Ok(())
    }
}

/// Bilan de `run_processors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessReport {
    pub ran: usize,
    pub skipped: usize,
}

struct Vars<'a> {
    ctx: &'a ProcessContext,
    map: BTreeMap<String, String>,
}

impl Vars<'_> {
    fn lib_path(&self, coords: &str) -> Result<String> {
        let rel = maven_path(coords)?;
        check_rel(&rel)?;
        Ok(self.ctx.libs_dir.join(rel).to_string_lossy().into_owned())
    }

    /// Valeur d'une entrée `data` : `[maven]`, `'littéral'`, `/fichier de l'installeur` ou texte brut.
    fn data_value(&self, raw: &str) -> Result<String> {
        if let Some(inner) = raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            self.lib_path(inner)
        } else if let Some(inner) = raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
            Ok(inner.to_string())
        } else if let Some(rest) = raw.strip_prefix('/') {
            check_rel(rest)?;
            Ok(self.ctx.work_dir.join("data").join(rest).to_string_lossy().into_owned())
        } else {
            Ok(raw.to_string())
        }
    }

    fn replace(&self, s: &str) -> Result<String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let end = after.find('}').ok_or_else(|| Error::Invalid(format!("accolade non fermée dans « {s} »")))?;
            let key = &after[..end];
            let val =
                self.map.get(key).ok_or_else(|| Error::Invalid(format!("variable inconnue {{{key}}} dans « {s} »")))?;
            out.push_str(val);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// Argument : `[maven]` -> chemin de library ; sinon substitution des `{VAR}` puis retrait des apostrophes.
    fn arg(&self, raw: &str) -> Result<String> {
        if let Some(inner) = raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            return self.lib_path(inner);
        }
        let s = self.replace(raw)?;
        Ok(match s.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
            Some(inner) => inner.to_string(),
            None => s,
        })
    }
}

fn build_vars<'a>(profile: &InstallerProfile, ctx: &'a ProcessContext) -> Result<Vars<'a>> {
    let mut vars = Vars { ctx, map: BTreeMap::new() };
    for (k, v) in &profile.data {
        let val = vars.data_value(&v.client)?;
        vars.map.insert(k.clone(), val);
    }
    let s = |p: &Path| p.to_string_lossy().into_owned();
    vars.map.insert("SIDE".into(), "client".into());
    vars.map.insert("MINECRAFT_JAR".into(), s(&ctx.minecraft_jar));
    vars.map.insert("ROOT".into(), s(&ctx.root));
    vars.map.insert("INSTALLER".into(), s(&profile.installer_path));
    vars.map.insert("LIBRARY_DIR".into(), s(&ctx.libs_dir));
    Ok(vars)
}

/// Extrait de l'installeur les fichiers `/data/...` référencés par les données côté client.
fn extract_data_files(profile: &InstallerProfile, ctx: &ProcessContext) -> Result<()> {
    let mut ar: Option<zip::ZipArchive<std::fs::File>> = None;
    for entry in profile.data.values() {
        let Some(rest) = entry.client.strip_prefix('/') else { continue };
        check_rel(rest)?;
        if ar.is_none() {
            ar = Some(profile.open()?);
        }
        let bytes = read_entry(ar.as_mut().expect("ouvert"), rest, MAX_ENTRY_BYTES)?;
        let dest = ctx.work_dir.join("data").join(rest);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(dest, bytes)?;
    }
    Ok(())
}

/// Sorties attendues (chemin, sha1) du processeur.
fn expected_outputs(p: &Processor, vars: &Vars) -> Result<Vec<(PathBuf, String)>> {
    p.outputs.iter().map(|(k, v)| Ok((PathBuf::from(vars.arg(k)?), vars.arg(v)?.to_lowercase()))).collect()
}

fn output_matches(path: &Path, sha1: &str) -> bool {
    std::fs::read(path).is_ok_and(|d| sha1_hex(&d).eq_ignore_ascii_case(sha1))
}

/// Exécute les processeurs côté client. Un processeur dont toutes les sorties sont déjà valides est sauté ;
/// après exécution, chaque sortie est vérifiée par sha1 (`Error::Integrity` sinon).
pub fn run_processors(
    profile: &InstallerProfile,
    ctx: &ProcessContext,
    runner: &dyn ProcessRunner,
) -> Result<ProcessReport> {
    let vars = build_vars(profile, ctx)?;
    let mut report = ProcessReport { ran: 0, skipped: 0 };
    let mut extracted = false;
    for p in profile.processors.iter().filter(|p| p.runs_on_client()) {
        let outputs = expected_outputs(p, &vars)?;
        if !outputs.is_empty() && outputs.iter().all(|(path, sha)| output_matches(path, sha)) {
            report.skipped += 1;
            continue;
        }
        if !extracted {
            extract_data_files(profile, ctx)?;
            extracted = true;
        }
        let jar = PathBuf::from(vars.lib_path(&p.jar)?);
        let classpath = p.classpath.iter().map(|c| vars.lib_path(c).map(PathBuf::from)).collect::<Result<Vec<_>>>()?;
        let args = p.args.iter().map(|a| vars.arg(a)).collect::<Result<Vec<_>>>()?;
        let spec = ProcessSpec { jar, classpath, args };
        runner.run(&spec).map_err(|e| match e {
            Error::Other(m) => Error::Other(format!("processeur NeoForge {} : {m}", p.jar)),
            other => other,
        })?;
        for (path, sha) in &outputs {
            let data =
                std::fs::read(path).map_err(|e| Error::Other(format!("sortie manquante {} : {e}", path.display())))?;
            let actual = sha1_hex(&data);
            if !actual.eq_ignore_ascii_case(sha) {
                return Err(Error::Integrity { expected: sha.clone(), actual });
            }
        }
        report.ran += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
