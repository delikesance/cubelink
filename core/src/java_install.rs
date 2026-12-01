//! Tâche J2 : téléchargement et installation d'un JRE Adoptium (sha256 + taille vérifiés,
//! extraction zip sécurisée, renommage atomique vers `<java_root>/jre-<major>`).
//!
//! Archives : `.zip` (Windows) et `.tar.gz` (Linux), mêmes garde-fous (chemins, tailles, liens).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::types::Error;

pub const DEFAULT_ADOPTIUM_URL: &str = "https://api.adoptium.net";
/// Versions majeures supportées.
pub const SUPPORTED_MAJORS: [u32; 4] = [8, 17, 21, 25];

const MAX_ENTRIES: usize = 50_000;
const MAX_FILE_BYTES: u64 = 1 << 30;
const MAX_TOTAL_BYTES: u64 = 2 << 30;
const MAX_DOWNLOAD_BYTES: u64 = 512 << 20;
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JrePackage {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub filename: String,
    /// Version majeure demandée (ajoutée pour que `install` sache où installer).
    pub major: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledJava {
    pub home: PathBuf,
    pub java_exe: PathBuf,
    pub major: u32,
}

/// Vérifie qu'un exécutable Java fonctionne et renvoie sa version majeure.
pub trait JavaProbe: Send + Sync {
    fn probe(&self, java_exe: &Path) -> Option<u32>;
}

/// Sonde réelle : lance `java -version` avec un délai maximal.
pub struct ProcessProbe;

impl JavaProbe for ProcessProbe {
    fn probe(&self, java_exe: &Path) -> Option<u32> {
        let (tx, rx) = std::sync::mpsc::channel();
        let exe = java_exe.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(crate::java::probe_with(&exe, crate::java::run_java_version).map(|i| i.major));
        });
        rx.recv_timeout(PROBE_TIMEOUT).ok().flatten()
    }
}

/// Nom d'OS Adoptium de la machine courante.
pub fn host_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

/// Architecture Adoptium de la machine courante.
pub fn host_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    }
}

fn net(e: reqwest::Error) -> Error {
    crate::http::net_error(e)
}

fn java_exe_rel() -> &'static str {
    if cfg!(windows) {
        "bin/java.exe"
    } else {
        "bin/java"
    }
}

mod extract;
mod install;
mod resolve;

use extract::*;
pub use install::*;
pub use resolve::*;

#[cfg(test)]
mod tests;
