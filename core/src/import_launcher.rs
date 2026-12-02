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

mod curseforge;
mod import;
mod modrinth;
mod plan;
mod prism;
mod reading;
mod scan;
mod types;

use curseforge::*;
pub use import::*;
use modrinth::*;
use plan::*;
use prism::*;
use reading::*;
pub use scan::*;
pub use types::*;

#[cfg(test)]
mod tests;
