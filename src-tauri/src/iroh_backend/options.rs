//! Réglages du backend P2P (délais, annuaire, résolveurs de mods inconnus) et leurs valeurs par défaut.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use core_lib::types::ManifestFile;
use core_lib::unknown_mods::UnknownReport;
use p2p_lib::friend_proto::FriendConfig;
use p2p_lib::presence::PresenceConfig;
use p2p_lib::relay;
use p2p_lib::transfer::resume::ResumeConfig;

use crate::p2p_backend::BoxFuture;

/// Sans aucun octet reçu pendant ce délai, le transfert passe en `failed` (message français).
pub const DEFAULT_INACTIVITY: Duration = Duration::from_secs(60);

/// Un téléchargement muet depuis ce délai est interrompu : l'adresse de l'hôte est re-résolue puis on réessaie.
pub const DEFAULT_STALL_RETRY: Duration = Duration::from_secs(15);

/// Calcule les mods hors catalogues (Modrinth, CurseForge) d'un dossier de jeu (injectable pour les tests).
pub type UnknownFn = Arc<dyn Fn(Vec<ManifestFile>, PathBuf) -> BoxFuture<'static, Vec<String>> + Send + Sync>;

fn default_unknown() -> UnknownFn {
    Arc::new(|files, dir| {
        Box::pin(async move {
            let p = crate::commands_browse::providers();
            core_lib::unknown_mods::find_unknown(&files, &dir, &p.modrinth, &p.cf)
                .await
                .map(|r| r.unknown)
                .unwrap_or_default()
        })
    })
}

/// Analyse avant téléchargement sur les sha1 du manifeste (injectable pour les tests).
pub type ManifestUnknownFn = Arc<dyn Fn(Vec<ManifestFile>) -> BoxFuture<'static, UnknownReport> + Send + Sync>;

fn default_manifest_unknown() -> ManifestUnknownFn {
    Arc::new(|files| {
        Box::pin(async move {
            let p = crate::commands_browse::providers();
            core_lib::unknown_mods::find_unknown_from_manifest(&files, &p.modrinth, &p.cf).await
        })
    })
}

#[derive(Clone)]
pub struct IrohOptions {
    /// Ouvre le port UDP sur la box (UPnP / NAT-PMP / PCP). `false` dans les tests : ne rien ouvrir sur la box de la
    /// machine de test.
    pub portmap: bool,
    pub unknown_finder: UnknownFn,
    pub manifest_unknown_finder: ManifestUnknownFn,
    pub resume: ResumeConfig,
    pub friend: FriendConfig,
    pub presence: PresenceConfig,
    /// Où publier nos adresses et chercher celles des amis (le code ami ne porte que la clé) : DHT Mainline en
    /// production (#136) ; dossier partagé en mode test, sans rien sur Internet.
    pub lookup: relay::Lookup,
    /// Délai sans octet reçu avant l'échec `failed` d'un transfert d'invité.
    pub inactivity: Duration,
    /// Délai sans octet reçu avant d'interrompre le fichier en cours pour re-résoudre l'hôte et reprendre.
    pub stall_retry: Duration,
}

impl Default for IrohOptions {
    fn default() -> Self {
        Self {
            portmap: true,
            lookup: relay::Lookup::Dht,
            unknown_finder: default_unknown(),
            manifest_unknown_finder: default_manifest_unknown(),
            resume: ResumeConfig::default(),
            friend: FriendConfig::default(),
            presence: PresenceConfig::default(),
            inactivity: DEFAULT_INACTIVITY,
            stall_retry: DEFAULT_STALL_RETRY,
        }
    }
}
