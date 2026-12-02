//! État de l'application : chemins, index du magasin, instances, identité, amis, session de jeu.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use core_lib::auth::device::DeviceCode;
use core_lib::instance::InstanceStore;
use core_lib::launch_run::RunningGame;
use core_lib::store::index::StoreIndex;
use core_lib::types::{Profile, Settings, TransferProgress, TrustLevel};
use p2p_lib::friends_db::FriendsDb;
use p2p_lib::identity::Identity;
use serde::Serialize;

use crate::p2p_backend::{P2pBackend, TransferControl};

/// Émetteur d'événements (Tauri en production, collecteur dans les tests).
pub type EventSink = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub instances: PathBuf,
    pub store: PathBuf,
    pub libraries: PathBuf,
    pub assets: PathBuf,
    pub versions: PathBuf,
    pub natives: PathBuf,
    pub java: PathBuf,
    pub loaders: PathBuf,
    pub logs: PathBuf,
    pub p2p: PathBuf,
    pub settings_file: PathBuf,
    /// Ancien fichier à compte unique (migré vers `accounts_file` puis supprimé).
    pub tokens_file: PathBuf,
    pub accounts_file: PathBuf,
    pub key_file: PathBuf,
    /// Jeton aléatoire du code ami (32 caractères hex), renouvelé par « Générer un nouveau code ».
    pub code_token_file: PathBuf,
    /// Ancien fichier (compteur `epoch` du code ami, jamais vérifié) : supprimé à la migration.
    pub legacy_epoch_file: PathBuf,
}

impl Paths {
    pub fn new(root: &Path) -> Self {
        let r = root.to_path_buf();
        Self {
            instances: r.join("instances"),
            store: r.join("store"),
            libraries: r.join("libraries"),
            assets: r.join("assets"),
            versions: r.join("versions"),
            natives: r.join("natives"),
            java: r.join("java"),
            loaders: r.join("loaders"),
            logs: r.join("logs"),
            p2p: r.join("p2p"),
            settings_file: r.join("settings.json"),
            tokens_file: r.join("auth").join("tokens.bin"),
            accounts_file: r.join("auth").join("accounts.bin"),
            key_file: r.join("auth").join("tokens.key"),
            code_token_file: r.join("p2p").join("friend_code_token"),
            legacy_epoch_file: r.join("p2p").join("friend_code_epoch"),
            root: r,
        }
    }

    pub fn create_all(&self) -> std::io::Result<()> {
        for d in [
            &self.root,
            &self.instances,
            &self.store,
            &self.libraries,
            &self.assets,
            &self.versions,
            &self.natives,
            &self.java,
            &self.loaders,
            &self.logs,
            &self.p2p,
        ] {
            std::fs::create_dir_all(d)?;
        }
        std::fs::create_dir_all(self.tokens_file.parent().unwrap_or(&self.root))
    }
}

/// Transfert d'invité en cours.
pub struct JoinSession {
    pub control: Arc<TransferControl>,
    pub last: Arc<Mutex<Option<TransferProgress>>>,
}

pub struct AppState {
    pub paths: Paths,
    pub store: Arc<StoreIndex>,
    pub instances: Arc<InstanceStore>,
    pub identity: Arc<Identity>,
    pub friends: Arc<FriendsDb>,
    /// Dernière fois que chaque ami a été vu en ligne.
    pub last_seen: Arc<crate::last_seen::LastSeen>,
    /// Jeton courant du code ami (source de vérité en mémoire ; le fichier le conserve d'un lancement à l'autre).
    pub code_token: Mutex<Option<p2p_lib::friend_code::Token>>,
    /// Lien ami `cubelink://add/…` reçu du système et pas encore repris par l'interface (voir `deeplink`).
    pub pending_link: Mutex<Option<String>>,
    /// Mods inconnus déjà acceptés (par sha256) : la case de confiance ne les redemande pas.
    pub trusted_mods: Arc<crate::trusted_mods::TrustedMods>,
    /// Par ami : le dernier `join_plan` montré (hash du manifeste, sha256 des fichiers qui demandent l'accord), vérifié
    /// au `join_start`.
    pub pending_trust: Mutex<std::collections::HashMap<String, crate::commands_join::PendingConsent>>,
    pub settings: Arc<Mutex<Settings>>,
    pub profile: Mutex<Option<Profile>>,
    pub pending_login: Mutex<Option<DeviceCode>>,
    /// Identifiant de l'instance en cours de préparation ou de jeu.
    pub game: Mutex<Option<String>>,
    /// Processus de jeu en cours (id de l'instance + poignée d'arrêt) ; vide pendant la préparation.
    pub game_handle: Mutex<Option<(String, Arc<RunningGame>)>>,
    /// Drapeau d'annulation de la préparation en cours (id de l'instance + drapeau). Posé avec `game` au clic sur « Jouer »,
    /// levé par `instances_kill` tant que le jeu n'est pas démarré, remis à vide par `GameGuard`.
    pub launch_cancel: Mutex<Option<(String, Arc<AtomicBool>)>>,
    /// Zone de jeu integree a la fenetre du launcher (Windows) : rideau et adoption de la fenetre du jeu.
    pub stage: crate::stage::Stage,
    pub join: Mutex<Option<JoinSession>>,
    /// Chemin du jar de l'agent LAN (ressource Tauri), s'il est présent.
    pub lan_agent: Mutex<Option<PathBuf>>,
    /// Vrai si l'agent LAN a fait planter la JVM : désactivé pour le reste de la session.
    pub lan_agent_off: std::sync::atomic::AtomicBool,
    /// Vrai pendant un balayage du cache (`store_gc`) : jamais deux en même temps.
    store_gc_running: AtomicBool,
    /// État du partage hôte (voir `commands_host`).
    pub host: Mutex<Option<crate::commands_host::HostState>>,
    /// Invitations reçues d'amis (mémoire seulement, voir `invites`).
    pub invites: Mutex<Vec<core_lib::types::Invite>>,
    /// Dernier envoi d'invitation par ami (anti-spam côté émetteur).
    pub invites_sent: Mutex<std::collections::HashMap<String, std::time::Instant>>,
    /// Pairs autorisés à rejoindre la partie en cours (invités, demandes acceptées, membres de groupe). Vidé à
    /// `host_stop_sharing` ; consulté par les autorisations du tunnel, du manifeste et des fichiers.
    pub access: Arc<crate::authz::SessionAccess>,
    /// Serveurs de groupe (Hearth) : groupes, baux, versions du monde, serveur dédié (voir `hearth`).
    pub hearth: Arc<crate::hearth::HearthRuntime>,
    /// Demandes à rejoindre reçues d'amis, en attente d'une décision de l'hôte (voir `invites`).
    pub join_requests: Mutex<Vec<crate::invites::JoinRequest>>,
    /// Amis (hex) à qui nous avons demandé à rejoindre et dont la réponse n'est pas arrivée.
    pub join_requests_out: Mutex<std::collections::HashSet<String>>,
    /// Instance invitée créée par le dernier `join_start` réussi (lue par `game_join_friend`).
    pub last_join_instance: Mutex<Option<String>>,
    backend: RwLock<Arc<dyn P2pBackend>>,
    /// Fermeture du launcher et démarrage du jeu ne se croisent jamais (voir `QuitGate`).
    pub quit: QuitGate,
    /// Test : saute l'installation du jeu (Mojang, loader, Java) après un transfert d'invité.
    pub skip_game_install: AtomicBool,
    /// Un vidage du cache est en cours (deux ne se croisent jamais, voir `commands_settings`).
    pub cache_busy: AtomicBool,
    pub emit: EventSink,
}

mod pending_backend;
mod quit_gate;
#[cfg(test)]
pub mod test_support;
#[cfg(test)]
mod tests;

pub use pending_backend::PendingBackend;
pub use quit_gate::{QuitGate, SpawnPass};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn default_settings() -> Settings {
    Settings {
        language: "fr".into(),
        default_ram_mb: core_lib::instance::RAM_AUTO,
        java_path: None,
        trust_default: TrustLevel::Ask,
        close_on_launch: false,
        share_mods: true,
        lan_auto: true,
        overlay_enabled: true,
        overlay_hotkey: core_lib::types::DEFAULT_OVERLAY_HOTKEY.into(),
        embedded_game: true,
        open_to_all_friends: false,
        start_with_os: true,
        ram_auto_migrated: true,
    }
}

/// Âge minimal d'un objet du cache délié pour être supprimé au balayage du démarrage.
pub const STORE_GC_STARTUP_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(3 * 86_400);
/// Idem après la suppression d'une instance. Jamais en dessous d'un jour : un objet déposé par une installation ou un
/// transfert en cours (pas encore lié) est protégé par son âge.
pub const STORE_GC_DELETE_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(86_400);

impl AppState {
    pub fn new(root: &Path, emit: EventSink, backend: Arc<dyn P2pBackend>) -> Result<Self, String> {
        let paths = Paths::new(root);
        paths.create_all().map_err(|_| "impossible de créer le dossier de données".to_string())?;
        let store = StoreIndex::open(paths.store.join("index.sqlite")).map_err(|e| crate::error::user_msg(&e))?;
        // Restauration d'identité déposée avant le redémarrage : avant toute ouverture de l'identité et de la base.
        match p2p_lib::identity_backup::apply_pending_import(&paths.p2p, Some(&paths.root.join("hearth"))) {
            Ok(true) => eprintln!("[Cubelink] identité restaurée depuis une sauvegarde"),
            Ok(false) => {}
            Err(e) => eprintln!("[Cubelink] restauration d'identité abandonnée, ancienne identité gardée : {e}"),
        }
        let identity = Identity::load_or_create(&paths.p2p).map_err(|e| crate::error::user_msg_any(&e))?;
        let friends = FriendsDb::open(paths.p2p.join("friends.db")).map_err(|e| crate::error::user_msg(&e))?;
        let settings = crate::commands_settings::load_settings(&paths.settings_file);
        let stage = crate::stage::Stage::default();
        stage.set_wanted(settings.embedded_game);
        let last_seen = Arc::new(crate::last_seen::LastSeen::open(paths.p2p.join("last_seen.json")));
        let trusted_mods = Arc::new(crate::trusted_mods::TrustedMods::open(paths.p2p.join("trusted_mods.json")));
        let instances = Arc::new(InstanceStore::new(paths.instances.clone()));
        let identity = Arc::new(identity);
        let friends = Arc::new(friends);
        let access = Arc::new(crate::authz::SessionAccess::default());
        {
            // Liste des invités du monde solo, à chaque changement (`host://guests`).
            let emit = emit.clone();
            access.observe(Arc::new(move |list| {
                if let Ok(v) = serde_json::to_value(&list) {
                    emit("host://guests", v);
                }
            }));
        }
        let hearth = crate::hearth::HearthRuntime::new(
            &paths.root,
            identity.clone(),
            friends.clone(),
            instances.clone(),
            access.clone(),
            emit.clone(),
        )?;
        Ok(Self {
            last_seen,
            code_token: Mutex::new(None),
            pending_link: Mutex::new(None),
            trusted_mods,
            pending_trust: Mutex::new(std::collections::HashMap::new()),
            instances,
            store: Arc::new(store),
            identity,
            friends,
            settings: Arc::new(Mutex::new(settings)),
            profile: Mutex::new(None),
            pending_login: Mutex::new(None),
            game: Mutex::new(None),
            game_handle: Mutex::new(None),
            launch_cancel: Mutex::new(None),
            stage,
            join: Mutex::new(None),
            lan_agent: Mutex::new(None),
            lan_agent_off: std::sync::atomic::AtomicBool::new(false),
            store_gc_running: AtomicBool::new(false),
            host: Mutex::new(None),
            invites: Mutex::new(Vec::new()),
            invites_sent: Mutex::new(std::collections::HashMap::new()),
            access,
            hearth,
            join_requests: Mutex::new(Vec::new()),
            join_requests_out: Mutex::new(std::collections::HashSet::new()),
            last_join_instance: Mutex::new(None),
            backend: RwLock::new(backend),
            quit: QuitGate::default(),
            skip_game_install: AtomicBool::new(false),
            cache_busy: AtomicBool::new(false),
            emit,
            paths,
        })
    }

    pub fn backend(&self) -> Arc<dyn P2pBackend> {
        self.backend.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_backend(&self, b: Arc<dyn P2pBackend>) {
        *self.backend.write().unwrap_or_else(|e| e.into_inner()) = b.clone();
        // Le backend a pu lire le jeton avant une régénération : on lui donne le jeton courant.
        b.set_code_token(self.code_token());
    }

    /// Balaie le cache du magasin : recalcule les références depuis les liens durs des instances puis supprime les
    /// objets délies depuis plus de `min_age` (voir `core_lib::store::gc::sweep`). Bloquant : à appeler hors du fil
    /// d'interface. `None` si le balayage est sauté (un autre est en cours, ou une instance se prépare ou tourne :
    /// ses fichiers sont en cours de liaison). Les échecs sont journalisés, jamais remontés au joueur.
    pub fn store_gc(&self, min_age: std::time::Duration) -> Option<core_lib::store::gc::GcReport> {
        if lock(&self.game).is_some() {
            return None;
        }
        if self.store_gc_running.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _reset = Reset(&self.store_gc_running);
        match core_lib::store::gc::sweep(&self.paths.store, &self.store, &self.paths.instances, min_age) {
            Ok(r) => {
                if r.removed.is_empty() && r.errors.is_empty() {
                    return Some(r);
                }
                eprintln!(
                    "[Cubelink] cache : {} objet(s) supprimé(s), {} Mo libérés, {} erreur(s){}",
                    r.removed.len(),
                    r.bytes_freed / (1024 * 1024),
                    r.errors.len(),
                    r.errors.first().map(|e| format!(" ({e})")).unwrap_or_default()
                );
                Some(r)
            }
            Err(e) => {
                eprintln!("[Cubelink] nettoyage du cache impossible : {e}");
                None
            }
        }
    }

    /// Lance `store_gc` en tâche de fond après `delay`.
    pub fn store_gc_later(self: &Arc<Self>, delay: std::time::Duration, min_age: std::time::Duration) {
        let st = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tauri::async_runtime::spawn_blocking(move || st.store_gc(min_age)).await;
        });
    }

    pub fn emit_event<T: Serialize>(&self, name: &str, payload: &T) {
        if let Ok(v) = serde_json::to_value(payload) {
            (self.emit)(name, v);
        }
    }
}
