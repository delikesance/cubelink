//! Loaders, profils et instances de jeu.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Loader {
    Vanilla,
    NeoForge,
    Fabric,
    Quilt,
    Forge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct LoaderSpec {
    pub loader: Loader,
    /// Version exacte du loader (ex. "21.1.77"). Vide pour Vanilla.
    pub version: String,
}

/// Profil de jeu. `Offline` sert aux tests E2E (drapeau de test, absent de l'interface publique).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Profile {
    Online { name: String, uuid: String },
    Offline { name: String, uuid: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub ram_mb: u32,
    pub mod_count: u32,
    /// Java propre à l'instance (surcharge le réglage global). `None` : réglage global.
    #[serde(default)]
    pub java_path: Option<String>,
    /// Arguments JVM supplémentaires, séparés par des espaces.
    #[serde(default)]
    pub jvm_args: String,
    /// Commande d'enrobage (Linux) : programme et arguments placés devant Java, séparés par des espaces
    /// (ex. `gamemoderun`, `mangohud`, `prime-run`). Vide : Java est lancé directement. Ignorée sous Windows.
    #[serde(default)]
    pub wrapper: String,
    /// Illustrations du modpack (icône, captures, couleur). Absent des anciens `instance.json`.
    #[serde(default)]
    pub art: Option<InstanceArt>,
    /// Origine du modpack (projet et version du catalogue). Absent des anciens `instance.json`, des
    /// instances créées à la main et des packs importés à la main que le catalogue ne reconnaît pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<PackOrigin>,
}

/// Projet et version d'un modpack du catalogue, enregistrés à l'installation. Sert à retrouver
/// l'illustration exacte (sans recherche par nom) et, plus tard, à proposer les mises à jour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PackOrigin {
    /// "curseforge" ou "modrinth".
    pub source: String,
    pub project_id: String,
    /// Identifiant de version du catalogue (Modrinth : id de version ; CurseForge : id de fichier).
    pub version_id: String,
}

/// Illustrations d'une instance. Les fichiers sont dans `<dossier de l'instance>/art/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct InstanceArt {
    /// "curseforge", "modrinth" ou "custom".
    pub source: String,
    pub project_id: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    /// "#rrggbb" en minuscules.
    #[serde(default)]
    pub color: Option<String>,
    /// Nom de fichier dans `art/`.
    #[serde(default)]
    pub icon: Option<String>,
    /// Noms de fichiers dans `art/`, la capture « featured » en premier (6 au plus).
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub page_url: Option<String>,
}
