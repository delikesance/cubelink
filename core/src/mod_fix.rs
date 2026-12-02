//! Correction automatique des problèmes de mods (Modrinth + CurseForge) : prévisualiser, appliquer, annuler.
//!
//! - `plan` n'écrit rien dans l'instance : il télécharge les candidats dans le magasin partagé et ne garde une
//!   action que si les métadonnées du jar téléchargé règlent réellement le problème.
//! - `apply` place les fichiers ; tout jar remplacé est déplacé dans `mods/.cubelink-backup/<id>/` avec un
//!   manifeste, et chaque activation / désactivation y est consignée.
//! - `undo` relit le manifeste et remet l'instance dans son état d'origine.
//!
//! Règle d'or : un pack de plusieurs centaines de mods ne doit jamais être cassé ; dans le doute, rien n'est
//! proposé (le problème passe dans `unresolved`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::browse::{self, BrowseKind, BrowseSource, Planned, ProgressCb, Providers};
use crate::mod_check::{self, DepDetail, Index, ModCheck, ModIssue};
use crate::mod_meta::{jar_meta, DepKind, JarMeta};
use crate::mods::{self, Provenance};
use crate::providers::curseforge_api::{self as cfapi, CfFile};
use crate::providers::modrinth_api::Version;
use crate::providers::modrinth_dl::{DlOptions, StoredObject};
use crate::store::index::StoreIndex;
use crate::store::link::link_into;
use crate::types::{Error, Loader, Result};
use crate::version_range::{self as vr, Flavor};

mod apply;
mod backup;
mod content;
mod identify;
mod names;
mod need;
mod plan;
mod plan_update;
mod resolve;
mod stage;

pub use apply::{apply, undo};
pub(crate) use backup::{backup_replaced, same_mod_in_instance};
pub use content::{check_content, ContentCheck, VersionVerdict};
pub use plan::plan;

pub const BACKUP_DIR: &str = ".cubelink-backup";
/// Sauvegardes conservées par instance.
const KEEP_BACKUPS: usize = 5;
/// Versions candidates téléchargées au plus par projet.
const MAX_TRIES: usize = 3;
/// Versions essayées quand on cherche une version d'un mod qui accepte une dépendance déjà installée.
const MAX_REALIGN_TRIES: usize = 10;
/// Profondeur maximale des dépendances de dépendances.
const MAX_DEPTH: u32 = 3;
/// Nombre maximal d'actions « installer » dans un plan.
const MAX_INSTALLS: usize = 40;
/// Projets de dépendances regardés au plus pour retrouver un mod par son identifiant.
const MAX_HINTS: usize = 8;

// ---------- Contrat (sérialisé vers l'interface) ----------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixAction {
    pub id: String,
    /// "install" | "update" | "enable" | "disable"
    pub kind: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// "modrinth" | "curseforge"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Jar existant concerné (mis à jour / désactivé / réactivé).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `ModIssue.file` des problèmes que l'action règle.
    pub issue_files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixUnresolved {
    pub file: String,
    pub mod_name: String,
    pub message: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixPlan {
    pub plan_id: String,
    pub actions: Vec<FixAction>,
    pub unresolved: Vec<FixUnresolved>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixFailure {
    pub title: String,
    pub error: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, specta::Type)]
pub struct FixResult {
    pub applied: Vec<String>,
    pub failed: Vec<FixFailure>,
    pub backup_id: Option<String>,
    pub check: ModCheck,
}

// ---------- Plan préparé (gardé en mémoire par l'application) ----------

#[derive(Clone)]
enum Op {
    /// Nom activé du jar.
    Enable(String),
    Disable(String),
    Install {
        pl: Box<Planned>,
        obj: StoredObject,
        replace: Vec<String>,
    },
}

#[derive(Clone)]
struct Step {
    action: FixAction,
    op: Op,
}

/// Plan calculé : la partie visible (`plan`) et les objets déjà téléchargés dans le magasin.
#[derive(Clone)]
pub struct PreparedFix {
    pub plan: FixPlan,
    /// Empreinte du dossier `mods` au moment du plan (voir [`mods_fingerprint`]).
    pub fingerprint: String,
    steps: Vec<Step>,
}

/// Empreinte du dossier `mods` (noms, tailles, dates des jars) : un plan n'est valable que tant qu'elle ne change pas.
pub fn mods_fingerprint(game_dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut items: Vec<(String, u64, u128)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(game_dir.join("mods")) {
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() || name.starts_with('.') {
                continue;
            }
            let ns = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            items.push((name, m.len(), ns));
        }
    }
    items.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    items.hash(&mut h);
    format!("{}-{:x}", items.len(), h.finish())
}

// ---------- Outils ----------

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_backup;
#[cfg(test)]
mod tests_install;
#[cfg(test)]
mod tests_resolve;
