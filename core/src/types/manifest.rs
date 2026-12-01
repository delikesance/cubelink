//! Manifeste d'une instance partagée.

use super::*;
use serde::{Deserialize, Serialize};

/// Un fichier du manifeste hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct ManifestFile {
    /// Chemin relatif dans l'instance, avec `/` (ex. "mods/create.jar").
    pub path: String,
    pub size: u64,
    pub sha256: Sha256Hex,
    /// SHA-1 (40 hex minuscules), propre aux jars de `mods/`. REVENDICATION de l'hôte, vérifiée
    /// par l'invité à la réception ; sert à interroger Modrinth avant téléchargement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    /// Empreinte CurseForge (murmur2) des jars de `mods/`. REVENDICATION de l'hôte, vérifiée à la réception ;
    /// sert à reconnaître avant téléchargement les mods publiés sur CurseForge et absents de Modrinth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_fingerprint: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Manifest {
    pub name: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub java_major: u32,
    pub files: Vec<ManifestFile>,
}
