//! Présence, transferts et réglages du lanceur.

use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Online,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum TransferPhase {
    Preparing,
    Receiving,
    Verifying,
    Launching,
    Paused,
    Failed,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct TransferProgress {
    pub phase: TransferPhase,
    pub files_done: u32,
    pub files_total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Octets par seconde, 0 si inconnu.
    pub speed_bps: u64,
    /// Message d'échec (phase `failed`), en français.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Paramètres de l'application (écran Paramètres). Forme alignée sur `src/services/types.ts`.
///
/// #55 : les anciens champs `allow_relay`, `relay_only` (relais publics n0) et `discovery` (découverte n0) n'existent
/// plus. Un ancien `settings.json` qui les contient se charge sans erreur (champs inconnus ignorés) et ils
/// disparaissent à la réécriture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Settings {
    pub language: String,
    /// Mémoire par défaut des instances (Mo). `0` : « Automatique », calculée au lancement selon le PC et le nombre de
    /// mods (`instance::auto_ram_mb`). Valeur par défaut : `0`.
    pub default_ram_mb: u32,
    pub java_path: Option<String>,
    pub trust_default: TrustLevel,
    pub close_on_launch: bool,
    /// Réglage du design : envoyer des mods à mes amis.
    pub share_mods: bool,
    /// Ouvrir automatiquement mon monde solo au réseau local (agent Java Cubelink, instances `Own`) pour que mes
    /// amis puissent le rejoindre sans manipulation. `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_lan_auto")]
    pub lan_auto: bool,
    /// Panneau superposé au jeu (amis, invitations) ouvert par un raccourci global. `true` par défaut.
    #[serde(default = "default_overlay_enabled")]
    pub overlay_enabled: bool,
    /// Raccourci global du panneau (format du plugin global-shortcut, p. ex. `Ctrl+Shift+C`).
    #[serde(default = "default_overlay_hotkey")]
    pub overlay_hotkey: String,
    /// Jeu intégré (Windows) : le jeu s'affiche dans la fenêtre du launcher. Lu au lancement du jeu : un jeu déjà
    /// ouvert n'est pas touché. `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_embedded_game")]
    pub embedded_game: bool,
    /// Inviter automatiquement tous mes amis en ligne quand mon monde s'ouvre (voir docs/hearth.md § 2). `false` par
    /// défaut : seuls les amis invités un par un, ou dont la demande à rejoindre est acceptée, peuvent entrer.
    #[serde(default)]
    pub open_to_all_friends: bool,
    /// Lancer Cubelink (en fond, sans fenêtre) à l'ouverture de session, pour rester joignable par ses amis.
    /// `true` par défaut (fichiers de réglages anciens : `true`).
    #[serde(default = "default_start_with_os")]
    pub start_with_os: bool,
    /// Interne : vrai une fois la migration « 4096 Mo (ancienne valeur d'usine) devient Automatique » faite. Absent des
    /// anciens fichiers (`false`) ; le front ne le modifie pas (`settings_set` garde la valeur actuelle).
    #[serde(default)]
    pub ram_auto_migrated: bool,
}

pub const DEFAULT_OVERLAY_HOTKEY: &str = "Ctrl+Shift+C";

pub(super) fn default_overlay_enabled() -> bool {
    true
}

pub(super) fn default_overlay_hotkey() -> String {
    DEFAULT_OVERLAY_HOTKEY.to_string()
}

pub(super) fn default_lan_auto() -> bool {
    true
}

pub(super) fn default_embedded_game() -> bool {
    true
}

pub(super) fn default_start_with_os() -> bool {
    true
}
