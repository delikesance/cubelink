//! Types du « Rejoindre » : plan montré, avertissements, consentement en attente, source du modpack.

use std::sync::Arc;

use core_lib::types::{Manifest, Profile};
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct JoinPlan {
    pub manifest: Manifest,
    /// Hash canonique du manifeste montré : à renvoyer tel quel à `join_start`, qui refuse un manifeste différent.
    pub manifest_hash: String,
    pub cached: usize,
    pub to_receive: usize,
    pub to_receive_bytes: u64,
    /// Mods que Modrinth ne reconnaît pas, calculés avant téléchargement sur les sha1 annoncés par l'hôte.
    pub unknown_mods: Vec<String>,
    /// Jars non vérifiés (sha1 absent, réseau, limite de débit) : traités comme inconnus, ils demandent l'accord.
    #[serde(default)]
    pub unknown_unchecked: Vec<String>,
    /// Scripts KubeJS (`kubejs/**/*.js`), exécutés par le jeu : ils demandent l'accord comme un mod inconnu.
    #[serde(default)]
    pub unknown_scripts: Vec<String>,
    /// Fichiers (mods inconnus ou non vérifiés, scripts) déjà acceptés lors d'un précédent « Rejoindre » (même contenu) :
    /// pas redemandés.
    #[serde(default)]
    pub unknown_trusted: Vec<String>,
    /// Jars inconnus ou non vérifiés servis par un ami en qui tu as confiance (« Installer ses mods sans me demander ») :
    /// installés sans accord. Les scripts KubeJS n'en font jamais partie, et ces jars ne sont pas mémorisés pour les
    /// autres amis.
    #[serde(default)]
    pub unknown_friend_trusted: Vec<String>,
    /// Avertissements affichés avant « Rejoindre et jouer » (jamais bloquants : la mesure peut être fausse).
    #[serde(default)]
    pub warnings: Vec<JoinWarning>,
}

/// Ce qui risque de faire échouer la partie après un long transfert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JoinWarning {
    /// Pas assez d'espace libre : `need` octets conseillés (reçu + marge), `free` octets libres.
    Disk { need: u64, free: u64 },
    /// Le compte actif est hors ligne : un hôte qui vérifie les comptes (online-mode) peut refuser la connexion.
    OfflineAccount,
}

/// Avertissements du plan : disque d'abord, puis compte hors ligne. Pure (mesures et profil passés en paramètres).
pub(super) fn join_warnings(to_receive_bytes: u64, free: Option<u64>, profile: Option<&Profile>) -> Vec<JoinWarning> {
    let mut out = Vec::new();
    if let Some((need, free)) = core_lib::disk::disk_shortfall(to_receive_bytes, free) {
        out.push(JoinWarning::Disk { need, free });
    }
    if matches!(profile, Some(Profile::Offline { .. })) {
        out.push(JoinWarning::OfflineAccount);
    }
    out
}

/// Ce que le dernier `join_plan` a montré pour un ami : `join_start` ne part que sur ce manifeste-là, et seulement avec
/// l'accord de l'utilisateur si `needs_consent` n'est pas vide.
#[derive(Debug, Clone, Default)]
pub struct PendingConsent {
    pub manifest_hash: String,
    /// sha256 des fichiers qui demandent l'accord (mods inconnus ou non vérifiés, scripts), pas encore acceptés.
    pub needs_consent: Vec<String>,
    /// sha256 des jars (inconnus ou non vérifiés) dispensés d'accord parce que l'ami a la confiance « toujours » ; la
    /// confiance est relue au départ (`check_consent`) : si elle a été retirée entre-temps, l'accord est redemandé.
    pub friend_jars: Vec<String>,
}

/// D'où vient le modpack d'un transfert : un ami qui partage sa partie, ou un membre d'un serveur de groupe.
#[derive(Debug, Clone)]
pub enum PackSource {
    Friend(String),
    /// `label` : nom du membre, qui nomme l'instance reçue ; `pin` : empreinte du modpack épinglé par le groupe, que le
    /// manifeste du membre doit avoir (`pack_pin_hash`) avant tout transfert.
    Member {
        key: String,
        group: [u8; 16],
        label: String,
        pin: String,
    },
}

impl PackSource {
    pub fn key(&self) -> &str {
        match self {
            PackSource::Friend(k) | PackSource::Member { key: k, .. } => k,
        }
    }

    /// Clé de l'accord en attente : un plan de modpack de groupe n'écrase pas celui d'un « Rejoindre ».
    pub(super) fn slot(&self) -> String {
        match self {
            PackSource::Friend(k) => k.clone(),
            PackSource::Member { key, group, .. } => format!("hearth:{}:{key}", hex::encode(group)),
        }
    }
}

/// Étape finale d'un transfert, une fois l'instance reçue (son identifiant et le manifeste reçu), avant d'annoncer « terminé ».
pub type Finish = Box<
    dyn FnOnce(Arc<AppState>, String, Manifest) -> crate::p2p_backend::BoxFuture<'static, Result<(), String>> + Send,
>;
