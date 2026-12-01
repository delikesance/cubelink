//! État de l'application : chemins, index du magasin, instances, identité, amis, session de jeu.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use core_lib::auth::device::DeviceCode;
use core_lib::instance::InstanceStore;
use core_lib::launch_run::RunningGame;
use core_lib::store::index::StoreIndex;
use core_lib::types::{Friend, ManifestFile, Presence, Profile, Settings, TransferProgress, TrustLevel, VerifyCode};
use core_lib::unknown_mods::UnknownReport;
use p2p_lib::friend_code::FriendCodePayload;
use p2p_lib::friends_db::FriendsDb;
use p2p_lib::identity::Identity;
use p2p_lib::invite::InviteMessage;
use p2p_lib::join_request::JoinAnswer;
use p2p_lib::transfer::plan::Plan;
use serde::Serialize;

use crate::p2p_backend::{BoxFuture, HostManifest, P2pBackend, ProgressFn, TransferControl};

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

/// Fermeture du launcher contre démarrage du jeu. Un java créé pendant que le launcher sort lui survivrait sans
/// personne pour le suivre (ni rideau, ni journal, ni arrêt propre) : dès que la fermeture est demandée plus aucun
/// jeu ne démarre, et un démarrage déjà engagé (du `spawn` jusqu'à ce que le jeu soit suivi) est attendu avant de
/// sortir. Chaque côté écrit son drapeau PUIS lit l'autre : au moins l'un des deux voit l'autre.
#[derive(Default)]
pub struct QuitGate {
    quitting: AtomicBool,
    spawning: AtomicBool,
}

/// Démarrage du jeu en cours ; le lâcher rend la main à une fermeture qui attend.
pub struct SpawnPass<'a>(&'a QuitGate);

impl Drop for SpawnPass<'_> {
    fn drop(&mut self) {
        self.0.spawning.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl QuitGate {
    /// La fermeture du launcher est demandée. Vrai : un démarrage de jeu est engagé, il faut attendre `spawning()`
    /// faux avant de sortir.
    pub fn begin_quit(&self) -> bool {
        self.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
        self.spawning()
    }

    /// La fermeture n'a pas quitté l'application (Cubelink masqué en fond) : les lancements suivants sont de nouveau permis.
    pub fn cancel_quit(&self) {
        self.quitting.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn spawning(&self) -> bool {
        self.spawning.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Avant de créer le processus du jeu. `None` : le launcher se ferme, le jeu ne doit pas démarrer.
    pub fn enter_spawn(&self) -> Option<SpawnPass<'_>> {
        self.spawning.store(true, std::sync::atomic::Ordering::SeqCst);
        let pass = SpawnPass(self);
        if self.quitting() {
            return None;
        }
        Some(pass)
    }
}

/// Délai maximal d'attente du backend P2P par une commande avant de renvoyer « en démarrage ».
const BACKEND_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const STARTING_MSG: &str = "le réseau entre amis est en cours de démarrage, réessayez dans un instant";

type Ready = Option<Result<Arc<dyn P2pBackend>, String>>;

/// Backend P2P en cours de démarrage : l'UI s'affiche tout de suite ; les opérations réseau asynchrones
/// attendent (bornées) que le vrai backend soit prêt, les lectures synchrones répondent « hors ligne ».
pub struct PendingBackend {
    tx: tokio::sync::watch::Sender<Ready>,
    rx: tokio::sync::watch::Receiver<Ready>,
    name: Mutex<Option<String>>,
}

impl Default for PendingBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingBackend {
    pub fn new() -> Self {
        let (tx, rx) = tokio::sync::watch::channel(None);
        Self { tx, rx, name: Mutex::new(None) }
    }

    /// Le backend réel est prêt : débloque les commandes en attente et rejoue le pseudo déclaré entre-temps.
    pub fn ready(&self, be: Arc<dyn P2pBackend>) {
        if let Some(n) = lock(&self.name).take() {
            be.set_display_name(&n);
        }
        self.tx.send_replace(Some(Ok(be)));
    }

    /// Le démarrage a échoué : les commandes en attente reçoivent ce message.
    pub fn failed(&self, msg: String) {
        self.tx.send_replace(Some(Err(msg)));
    }

    fn current(&self) -> Option<Arc<dyn P2pBackend>> {
        match &*self.rx.borrow() {
            Some(Ok(b)) => Some(b.clone()),
            _ => None,
        }
    }

    async fn wait(&self) -> Result<Arc<dyn P2pBackend>, String> {
        let mut rx = self.rx.clone();
        let fut = rx.wait_for(|v| v.is_some());
        let got = tokio::time::timeout(BACKEND_WAIT, fut).await.map_err(|_| STARTING_MSG.to_string())?;
        let v = got.map_err(|_| STARTING_MSG.to_string())?;
        match v.as_ref() {
            Some(Ok(b)) => Ok(b.clone()),
            Some(Err(e)) => Err(e.clone()),
            None => Err(STARTING_MSG.to_string()),
        }
    }
}

impl P2pBackend for PendingBackend {
    fn presence(&self, public_key: &str) -> Presence {
        self.current().map(|b| b.presence(public_key)).unwrap_or(Presence::Offline)
    }
    fn set_display_name(&self, name: &str) {
        match self.current() {
            Some(b) => b.set_display_name(name),
            None => *lock(&self.name) = Some(name.to_string()),
        }
    }
    fn set_code_token(&self, token: p2p_lib::friend_code::Token) {
        if let Some(b) = self.current() {
            b.set_code_token(token);
        }
    }
    fn recontact_friend(&self, public_key: String) {
        if let Some(b) = self.current() {
            b.recontact_friend(public_key);
        }
    }
    fn send_request(&self, target: FriendCodePayload, my_name: String) -> BoxFuture<'_, Result<VerifyCode, String>> {
        Box::pin(async move { self.wait().await?.send_request(target, my_name).await })
    }
    fn accept_request(&self, public_key: String) -> BoxFuture<'_, Result<Option<Friend>, String>> {
        Box::pin(async move { self.wait().await?.accept_request(public_key).await })
    }
    fn refuse_request(&self, public_key: String) -> BoxFuture<'_, Result<bool, String>> {
        Box::pin(async move { self.wait().await?.refuse_request(public_key).await })
    }
    fn fetch_manifest(&self, friend_public_key: String) -> BoxFuture<'_, Result<HostManifest, String>> {
        Box::pin(async move { self.wait().await?.fetch_manifest(friend_public_key).await })
    }
    fn fetch_group_manifest(&self, member: String, group: [u8; 16]) -> BoxFuture<'_, Result<HostManifest, String>> {
        Box::pin(async move { self.wait().await?.fetch_group_manifest(member, group).await })
    }
    fn find_unknown_mods(&self, files: Vec<ManifestFile>, game_dir: PathBuf) -> BoxFuture<'_, Vec<String>> {
        Box::pin(async move {
            match self.wait().await {
                Ok(b) => b.find_unknown_mods(files, game_dir).await,
                Err(_) => vec![],
            }
        })
    }
    fn find_unknown_from_manifest(&self, files: Vec<ManifestFile>) -> BoxFuture<'_, UnknownReport> {
        Box::pin(async move {
            match self.wait().await {
                Ok(b) => b.find_unknown_from_manifest(files).await,
                Err(_) => UnknownReport::default(),
            }
        })
    }
    fn send_invite(&self, public_key: String, msg: InviteMessage) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.wait().await?.send_invite(public_key, msg).await })
    }
    fn send_join_request(&self, public_key: String) -> BoxFuture<'_, Result<JoinAnswer, String>> {
        Box::pin(async move { self.wait().await?.send_join_request(public_key).await })
    }
    fn answer_join_request(&self, public_key: &str, accept: bool) -> bool {
        self.current().is_some_and(|b| b.answer_join_request(public_key, accept))
    }
    fn host_start_sharing(&self, instance_id: String, world_port: u16) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move { self.wait().await?.host_start_sharing(instance_id, world_port).await })
    }
    fn host_stop_sharing(&self) {
        if let Some(b) = self.current() {
            b.host_stop_sharing();
        }
    }
    fn host_set_world_port(&self, port: u16) {
        if let Some(b) = self.current() {
            b.host_set_world_port(port);
        }
    }
    fn host_cancel_join_requests(&self) {
        if let Some(b) = self.current() {
            b.host_cancel_join_requests();
        }
    }
    fn join_open_tunnel(&self, friend_public_key: String) -> BoxFuture<'_, Result<u16, String>> {
        Box::pin(async move { self.wait().await?.join_open_tunnel(friend_public_key).await })
    }
    fn hearth_open_tunnel(&self, holder: String) -> BoxFuture<'_, Result<u16, String>> {
        Box::pin(async move { self.wait().await?.hearth_open_tunnel(holder).await })
    }
    fn join_close_tunnel(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(b) = self.current() {
                b.join_close_tunnel().await;
            }
        })
    }
    fn receive_files(
        &self,
        friend_public_key: String,
        transfer_id: String,
        plan: Plan,
        progress: ProgressFn,
        control: Arc<TransferControl>,
    ) -> BoxFuture<'_, Result<(), core_lib::types::Error>> {
        Box::pin(async move {
            let b = self.wait().await.map_err(core_lib::types::Error::Other)?;
            b.receive_files(friend_public_key, transfer_id, plan, progress, control).await
        })
    }
}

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

#[cfg(test)]
mod quit_tests {
    use super::QuitGate;

    #[test]
    fn fermeture_demandee_plus_aucun_jeu_ne_demarre() {
        let g = QuitGate::default();
        let pass = g.enter_spawn();
        assert!(pass.is_some() && g.spawning(), "hors fermeture : le jeu demarre");
        drop(pass);
        assert!(!g.spawning());
        assert!(!g.begin_quit(), "aucun demarrage engage : le launcher sort tout de suite");
        assert!(g.quitting());
        assert!(g.enter_spawn().is_none(), "fermeture demandee : pas de java derriere le launcher");
        assert!(!g.spawning(), "le refus ne retient pas la fermeture");
    }

    #[test]
    fn fermeture_pendant_le_demarrage_attend_puis_le_jeu_est_arrete() {
        let g = QuitGate::default();
        let pass = g.enter_spawn().expect("demarrage engage avant la fermeture");
        assert!(g.begin_quit(), "le launcher doit attendre la fin du demarrage");
        // le lanceur relit le drapeau une fois le processus cree : il l'arrete, puis rend la main
        assert!(g.quitting());
        drop(pass);
        assert!(!g.spawning(), "la fermeture peut se terminer");
    }
}

#[cfg(test)]
mod gc_tests {
    use super::test_support::test_state;
    use core_lib::store::index::object_rel_path;
    use core_lib::store::link::link_into;
    use core_lib::types::{Loader, LoaderSpec};
    use std::time::Duration;

    fn put(st: &super::AppState, seed: u8) -> (String, std::path::PathBuf) {
        let content = vec![seed; 4096];
        let sha = core_lib::store::hash::sha256_reader(&content[..]).unwrap();
        let rel = object_rel_path(&sha).unwrap();
        let p = st.paths.store.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &content).unwrap();
        st.store.insert(&sha, &rel, content.len() as u64).unwrap();
        (sha, p)
    }

    #[test]
    fn balayage_du_cache_apres_suppression_d_instance() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let vanilla = || LoaderSpec { loader: Loader::Vanilla, version: String::new() };
        let (a, b) = (
            st.instances.create("A", "1.21.1", vanilla(), 2048).unwrap(),
            st.instances.create("B", "1.21.1", vanilla(), 2048).unwrap(),
        );
        let (sha_own, p_own) = put(&st, 1);
        let (sha_shared, p_shared) = put(&st, 2);
        link_into(&st.instances.game_dir(&a.id).unwrap(), "mods/own.jar", &p_own).unwrap();
        link_into(&st.instances.game_dir(&a.id).unwrap(), "mods/shared.jar", &p_shared).unwrap();
        link_into(&st.instances.game_dir(&b.id).unwrap(), "mods/shared.jar", &p_shared).unwrap();
        st.instances_delete(&a.id).unwrap();

        // Une instance qui se prépare : balayage sauté.
        *super::lock(&st.game) = Some(b.id.clone());
        assert!(st.store_gc(Duration::ZERO).is_none());
        *super::lock(&st.game) = None;
        // Un balayage déjà en cours : sauté aussi.
        st.store_gc_running.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(st.store_gc(Duration::ZERO).is_none());
        st.store_gc_running.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(p_own.exists());

        let r = st.store_gc(Duration::ZERO).expect("balayage exécuté");
        assert_eq!(r.removed, vec![sha_own.clone()]);
        assert!(!p_own.exists() && st.store.get(&sha_own).unwrap().is_none());
        assert!(p_shared.exists());
        assert_eq!(st.store.get(&sha_shared).unwrap().unwrap().refs, 1);
        assert!(!st.store_gc_running.load(std::sync::atomic::Ordering::SeqCst), "verrou relâché");
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;
    use crate::p2p_backend::UnavailableBackend;

    pub type Events = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

    pub fn test_state(dir: &Path) -> (Arc<AppState>, Events) {
        let events: Events = Arc::new(Mutex::new(Vec::new()));
        let ev = events.clone();
        let sink: EventSink = Arc::new(move |n, v| lock(&ev).push((n.to_string(), v)));
        (Arc::new(AppState::new(dir, sink, Arc::new(UnavailableBackend)).unwrap()), events)
    }
}
