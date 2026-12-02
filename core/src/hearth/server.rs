//! Hearth : serveur dédié d'un groupe (voir `docs/hearth.md`, § 6 et § 7).
//!
//! * [`ServerInstaller`] installe le serveur par loader (vanilla, Fabric, Quilt, Forge, NeoForge) dans un dossier ;
//! * [`sync_server_mods`] copie les mods du modpack sans ceux qui ne servent qu'au client ;
//! * [`DedicatedServer`] lance le serveur en arrière-plan, le pilote par son entrée standard (`save-off`,
//!   `save-all flush`, `save-on`, `stop`) et en attend les confirmations dans sa sortie.
//!
//! Le texte lu dans la sortie du serveur est traité comme une donnée non fiable : les lignes sont bornées, les
//! confirmations se reconnaissent sur le message (pas sur un message de chat), et rien ici ne l'exécute.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::Read;
use std::net::TcpListener;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::java::{
    check_configured, default_search_dirs, find_installed, required_java_major, select_for, ConfiguredJava,
};
use crate::java_install;
use crate::loader::fabric::FabricClient;
use crate::loader::forge::ForgeClient;
use crate::loader::neoforge::NeoForgeClient;
use crate::loader::quilt::QuiltClient;
use crate::mojang::versions::{sha1_hex, DownloadInfo, JavaVersion, VersionsClient, DEFAULT_MANIFEST_URL};
use crate::types::{Error, Loader, LoaderSpec, Result};

mod config;
mod dedicated;
mod install_files;
mod install_types;
mod installer;
mod mods;
mod output;
mod running;

pub use config::{
    eula_accepted, eula_text, free_port, ram_pressure_warning, render_server_properties, server_jvm_args,
    server_ram_mb, SERVER_RAM_MAX_MB, SERVER_RAM_MIN_MB,
};
pub use install_files::detect_forge_launch;
pub(super) use install_files::write_atomic;
pub use install_types::{InstallRequest, InstalledServer, LineSink, ServerInstaller, ServerSources};
pub use installer::resolve_java;
pub use mods::{
    client_only_reason, filter_server_mods, jar_side_info, sync_server_mods, ModFilter, ModSideInfo, Side, SkippedMod,
    KNOWN_CLIENT_ONLY,
};
pub use output::{diagnose_failure, is_ready_line, is_save_off_line, is_save_on_line, is_saved_line, log_message};
pub use running::{DedicatedServer, ServerConfig, StopOutcome};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dedicated;
#[cfg(test)]
mod tests_install;
#[cfg(test)]
mod tests_mods;
