//! Exposition réseau du serveur dédié (voir `docs/hearth.md`, § 6.7).
//!
//! Le serveur d'un groupe ne doit écouter que sur la boucle locale : les amis arrivent par le tunnel P2P, et rien d'autre
//! ne doit être joignable depuis le réseau de l'hôte. Deux protections :
//!
//! * **avant le démarrage** : [`harden_configs`] réécrit les configurations connues des mods qui ouvrent un port web
//!   (Dynmap, BlueMap, Squaremap) ou UDP (Simple Voice Chat) pour les lier à `127.0.0.1`. Le jar de Simple Voice Chat
//!   n'est de toute façon pas chargé côté serveur (`server::filter_server_mods`, le tunnel ne transporte pas l'UDP) ;
//! * **après `Done (`** : [`audit`] liste les sockets en écoute du processus Java (`/proc` sous Linux, `GetExtendedTcpTable`
//!   et `GetExtendedUdpTable` sous Windows). Toute écoute hors boucle locale arrête le serveur ([`exposure_message`]).
//!
//! Les fichiers de configuration viennent de mods tiers : ils sont lus bornés, réécrits ligne à ligne sans analyseur
//! complet, et un fichier absent n'est jamais créé (un fichier partiel pourrait casser la migration du mod).

// ---------------------------------------------------------------------------------------------------------------
// Chat vocal
// ---------------------------------------------------------------------------------------------------------------

/// Identifiants de Simple Voice Chat (`voicechat` dans `fabric.mod.json` / `mods.toml`).
pub const VOICE_CHAT_IDS: &[&str] = &["voicechat", "simple-voice-chat", "simple_voice_chat"];

/// Texte affiché quand le chat vocal est retiré du serveur.
pub const VOICE_UNSUPPORTED: &str = "Chat vocal non pris en charge";

pub fn is_voice_chat_id(id: &str) -> bool {
    VOICE_CHAT_IDS.iter().any(|v| v.eq_ignore_ascii_case(id))
}

/// Le nom du jar évoque Simple Voice Chat (ou un de ses addons) : repère rapide, sans ouvrir le jar, pour la carte.
pub fn is_voice_chat_file(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".jar") && ["voicechat", "voice-chat", "voice_chat"].iter().any(|k| n.contains(k))
}

// ---------------------------------------------------------------------------------------------------------------
// Réécriture des configurations (fonctions pures)
// ---------------------------------------------------------------------------------------------------------------

mod configs;
mod listeners;
mod probable;

pub use configs::*;
pub use listeners::*;
pub use probable::*;

#[cfg(test)]
mod tests;
