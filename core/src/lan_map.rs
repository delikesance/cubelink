//! Correspondance de noms pour l'agent LAN (`core/resources/lan-agent`).
//!
//! L'agent appelle par réflexion quelques membres de Minecraft (`Minecraft.getInstance`, `IntegratedServer.publishServer`…).
//! Ces noms ne sont lisibles qu'avec NeoForge et Minecraft 26.x ; sinon il faut les traduire :
//! - jeu obfusqué (vanilla) : noms `official` (obfusqués), via `client_mappings` (ProGuard) du JSON de version ;
//! - Fabric / Quilt : noms `intermediary`, via `client_mappings` puis le tiny `mappings/mappings.tiny` du jar
//!   `net.fabricmc:intermediary` (déjà présent dans les bibliothèques du profil).
//!
//! Le fichier produit est minuscule (une dizaine de lignes) ; le téléchargement (~10 Mo) n'a lieu qu'une fois par version.

/// Espace de noms du jeu à l'exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// Noms obfusqués Mojang (vanilla).
    Official,
    /// Noms intermediary (Fabric, Quilt).
    Intermediary,
    /// Noms SRG (Forge 1.7.10 → 1.12.2) : table embarquée par version, aucun téléchargement.
    Srg,
}

impl Runtime {
    fn label(self) -> &'static str {
        match self {
            Runtime::Official => "official",
            Runtime::Intermediary => "intermediary",
            Runtime::Srg => "srg",
        }
    }
}

mod build;
mod proguard;
mod srg;
mod tiny;

pub use build::*;
use proguard::*;
pub use srg::*;
use tiny::*;

#[cfg(test)]
mod tests;
