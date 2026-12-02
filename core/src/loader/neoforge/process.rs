//! Exécution des processeurs de l'installeur (Java injectable).

use super::*;
use crate::loader::installer_zip::{check_rel, read_entry};
use crate::mojang::libraries::maven_path;
use crate::mojang::versions::sha1_hex;
use crate::types::{Error, Result};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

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

pub(super) fn manifest_main_class(jar: &Path) -> Result<String> {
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

pub(super) struct Vars<'a> {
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

pub(super) fn build_vars<'a>(profile: &InstallerProfile, ctx: &'a ProcessContext) -> Result<Vars<'a>> {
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
pub(super) fn extract_data_files(profile: &InstallerProfile, ctx: &ProcessContext) -> Result<()> {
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
pub(super) fn expected_outputs(p: &Processor, vars: &Vars) -> Result<Vec<(PathBuf, String)>> {
    p.outputs.iter().map(|(k, v)| Ok((PathBuf::from(vars.arg(k)?), vars.arg(v)?.to_lowercase()))).collect()
}

pub(super) fn output_matches(path: &Path, sha1: &str) -> bool {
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
