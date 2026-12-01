//! Commandes « rejoindre le monde d'un ami » : plan, transfert, pause, reprise, annulation.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use core_lib::guest;
use core_lib::types::{Error, Manifest, Profile, TransferPhase, TransferProgress, TrustLevel};
use p2p_lib::transfer::plan::{compute_plan, to_join_summary, DiskCache, Plan};
use serde::Serialize;
use tauri::State;

use crate::error::{sanitize, user_msg};
use crate::p2p_backend::{HostManifest, ProgressFn, TransferControl};
use crate::state::{lock, AppState, JoinSession};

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
fn join_warnings(to_receive_bytes: u64, free: Option<u64>, profile: Option<&Profile>) -> Vec<JoinWarning> {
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
    fn slot(&self) -> String {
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

/// Script KubeJS, exécuté par le jeu.
fn is_script(path: &str) -> bool {
    path.starts_with("kubejs/") && path.to_ascii_lowercase().ends_with(".js")
}

fn progress(phase: TransferPhase) -> TransferProgress {
    TransferProgress { phase, files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0, speed_bps: 0, error: None }
}

/// Étape où une erreur survient (change le sens d'une erreur réseau).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Receive,
    Install,
}

fn disk_full(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::StorageFull
        || matches!(e.raw_os_error(), Some(112) | Some(28) | Some(39) | Some(122))
}

/// Message d'échec reconnaissable par l'interface (phase `failed`).
pub fn failure_message(e: &Error, stage: Stage) -> String {
    match e {
        Error::Io(io) if disk_full(io) => "disque plein : libérez de l'espace puis reprenez".into(),
        Error::Integrity { .. } => "fichier corrompu : le contenu reçu ne correspond pas à l'empreinte annoncée".into(),
        Error::Cancelled => "annulé".into(),
        Error::Network(_) if stage == Stage::Receive => {
            "l'ami s'est déconnecté : réessayez quand il est en ligne".into()
        }
        Error::Auth(_) if stage == Stage::Receive => "l'ami a refusé le transfert".into(),
        Error::NotFound(m) | Error::Other(m) | Error::Invalid(m) if m.to_lowercase().contains("java") => {
            "Java introuvable : installez-le ou indiquez son chemin dans les paramètres".into()
        }
        other => user_msg(other),
    }
}

/// Date UTC `AAAA-MM-JJ hh:mm:ss` (sans dépendance), pour le journal des échecs.
fn utc_now() -> String {
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Algorithme de Howard Hinnant (jours depuis 1970 -> date civile).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Texte technique complet d'un échec d'installation (étape, détail, cause) : jamais montré tel quel dans l'interface
/// sans action de l'utilisateur (bloc « Détails »), toujours écrit dans `join-errors.log`.
pub fn technical_details(step: &str, detail: &str, e: &Error) -> String {
    format!("étape : {step}\ndétail : {detail}\nerreur : {e}\ndebug : {e:?}")
}

fn failed(msg: String, last: Option<TransferProgress>) -> TransferProgress {
    let base = last.unwrap_or_else(|| progress(TransferPhase::Failed));
    TransferProgress { phase: TransferPhase::Failed, error: Some(msg), speed_bps: 0, ..base }
}

impl AppState {
    /// Échec d'une étape de `run_join` : journalise TOUT (fichier + stderr), prévient l'interface (événement
    /// `transfer://error_details`) et renvoie le message court affichable (« Étape : cause » si la cause est générique).
    fn join_fail(&self, step: &str, detail: &str, e: &Error, stage: Stage) -> String {
        let base = failure_message(e, stage);
        let short = if base == user_msg(e) { format!("{step} : {base}") } else { base };
        let details = technical_details(step, detail, e);
        tracing::warn!("join échoué ({step}) : {e:?} ({detail})");
        let log = self.paths.logs.join("join-errors.log");
        let _ = std::fs::create_dir_all(&self.paths.logs);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            use std::io::Write;
            let _ = writeln!(f, "[{}] {}\nmessage affiché : {short}\n", utc_now(), details.replace('\n', "\n  "));
        }
        self.emit_event(
            "transfer://error_details",
            &serde_json::json!({ "step": step, "message": short, "details": details, "log_file": "join-errors.log" }),
        );
        short
    }

    pub(crate) fn check_friend(&self, key: &str) -> Result<(), String> {
        let known = key.len() == 64 && self.friends.is_friend(key).map_err(|e| user_msg(&e))?;
        if known {
            Ok(())
        } else {
            Err("cet ami est inconnu".into())
        }
    }

    /// L'ami a le réglage « Installer ses mods sans me demander ». Une erreur de lecture vaut « demander ».
    fn friend_trusts_mods(&self, key: &str) -> bool {
        matches!(self.friends.get_friend(key), Ok(Some(f)) if f.trust == TrustLevel::Always)
    }

    async fn host_plan(&self, src: &PackSource) -> Result<(HostManifest, Plan), String> {
        let hm = match src {
            PackSource::Friend(k) => self.backend().fetch_manifest(k.clone()).await,
            PackSource::Member { key, group, .. } => self.backend().fetch_group_manifest(key.clone(), *group).await,
        }
        .map_err(|e| sanitize(&e))?;
        if let PackSource::Member { label, pin, .. } = src {
            if core_lib::manifest::pack_pin_hash(&hm.manifest) != *pin {
                return Err(format!("{label} n'a pas le même modpack que le groupe : une mise à jour du modpack est peut-être en attente."));
            }
        }
        let plan = compute_plan(&hm.manifest, &DiskCache { index: &self.store, root: &self.paths.store })
            .map_err(|e| user_msg(&e))?;
        Ok((hm, plan))
    }

    pub async fn join_plan(&self, friend_public_key: &str) -> Result<JoinPlan, String> {
        self.check_friend(friend_public_key)?;
        self.plan_for(&PackSource::Friend(friend_public_key.to_string())).await
    }

    /// Plan du transfert depuis `src` : ce qui sera reçu, et ce qui demande l'accord (retenu pour `start_transfer`).
    pub(crate) async fn plan_for(&self, src: &PackSource) -> Result<JoinPlan, String> {
        let friend_public_key = src.key();
        let (hm, plan) = self.host_plan(src).await?;
        let (cached, to_receive, to_receive_bytes) = to_join_summary(&plan);
        // Revendication de l'hôte (sha1 du manifeste), re-vérifiée à la réception puis localement
        // (`transfer://unknown_mods`, voir `run_join`). Échec réseau : liste vide + `unknown_unchecked`.
        let report = self.backend().find_unknown_from_manifest(hm.manifest.files.clone()).await;
        // Un jar non vérifié n'est pas présumé sûr : il demande l'accord comme un inconnu (un hôte qui omet les sha1 ne
        // contourne pas la case de confiance). De même pour les scripts KubeJS.
        let files = &hm.manifest.files;
        let scripts: Vec<String> = files.iter().filter(|f| is_script(&f.path)).map(|f| f.path.clone()).collect();
        let (mut unknown_mods, mut unknown_trusted) = self.trusted_mods.split(report.unknown, files);
        let (mut unknown_unchecked, t2) = self.trusted_mods.split(report.unchecked, files);
        let (unknown_scripts, t3) = self.trusted_mods.split(scripts, files);
        unknown_trusted.extend(t2);
        unknown_trusted.extend(t3);
        // Ami de confiance : ses jars inconnus ou non vérifiés ne demandent plus l'accord. Les scripts KubeJS (code exécuté
        // par le jeu) le demandent toujours, et les exécutables sont déjà refusés par la validation du manifeste.
        let mut unknown_friend_trusted = Vec::new();
        let mut friend_jars = Vec::new();
        if self.friend_trusts_mods(friend_public_key) {
            unknown_friend_trusted.append(&mut unknown_mods);
            unknown_friend_trusted.append(&mut unknown_unchecked);
            friend_jars =
                files.iter().filter(|f| unknown_friend_trusted.contains(&f.path)).map(|f| f.sha256.clone()).collect();
        }
        // Ce que l'utilisateur accepte en cochant la case : vérifié et enregistré au `join_start`.
        let needs: Vec<&String> = unknown_mods.iter().chain(&unknown_unchecked).chain(&unknown_scripts).collect();
        let needs_consent: Vec<String> =
            files.iter().filter(|f| needs.contains(&&f.path)).map(|f| f.sha256.clone()).collect();
        let manifest_hash = core_lib::manifest::manifest_hash(&hm.manifest);
        lock(&self.pending_trust)
            .insert(src.slot(), PendingConsent { manifest_hash: manifest_hash.clone(), needs_consent, friend_jars });
        // Espace libre du disque qui porte le magasin (les instances sont en général sur le même volume ; approximation
        // assumée). Mesure impossible : pas d'avertissement.
        let profile = self.active_profile_offline_read();
        // `df` (hors Windows) est un processus : mesure sur un thread dédié pour ne pas bloquer le runtime async.
        let store = self.paths.store.clone();
        let free = tokio::task::spawn_blocking(move || core_lib::disk::free_space_near(&store)).await.ok().flatten();
        let warnings = join_warnings(to_receive_bytes, free, profile.as_ref());
        Ok(JoinPlan {
            manifest: hm.manifest,
            manifest_hash,
            cached,
            to_receive,
            to_receive_bytes,
            unknown_mods,
            unknown_unchecked,
            unknown_scripts,
            unknown_trusted,
            unknown_friend_trusted,
            warnings,
        })
    }

    /// Vérifie, côté Rust, que `join_start` part sur le manifeste montré par le dernier `join_plan` (`manifest_hash`) et
    /// que l'utilisateur a donné son accord (`accept_unknown`) s'il y avait des fichiers à accepter. Enregistre l'accord.
    fn check_consent(
        &self,
        src: &PackSource,
        hm: &HostManifest,
        manifest_hash: &str,
        accept_unknown: bool,
    ) -> Result<(), String> {
        let key = src.key();
        const CHANGED: &str =
            "La partie de ton ami a changé depuis l'affichage du plan : vérifie le nouveau plan avant de rejoindre.";
        let live = core_lib::manifest::manifest_hash(&hm.manifest);
        if !live.eq_ignore_ascii_case(manifest_hash) {
            return Err(CHANGED.into());
        }
        let pending = lock(&self.pending_trust).get(&src.slot()).cloned();
        let Some(pending) = pending.filter(|p| p.manifest_hash == live) else {
            return Err(CHANGED.into());
        };
        // La confiance de l'ami est relue ici, pas reprise du plan : retirée entre le plan et le départ, elle redemande l'accord.
        let friend_jars: &[String] = if self.friend_trusts_mods(key) { &[] } else { &pending.friend_jars };
        let needs: Vec<&str> = pending
            .needs_consent
            .iter()
            .chain(friend_jars)
            .map(String::as_str)
            .filter(|h| !self.trusted_mods.contains(h))
            .collect();
        if needs.is_empty() {
            return Ok(());
        }
        if !accept_unknown {
            return Err(
                "Des mods inconnus ou non vérifiés demandent ton accord : ouvre « Rejoindre » dans Cubelink pour les voir et les accepter."
                    .into(),
            );
        }
        self.trusted_mods.add_all(needs);
        Ok(())
    }

    /// `ram_mb` : RAM de l'instance invitée (`None` ou 0 : « Par défaut », valeur globale). `manifest_hash` : celui du
    /// plan montré (`JoinPlan::manifest_hash`) ; `accept_unknown` : la case de confiance (voir [`Self::check_consent`]).
    pub async fn join_start(
        self: &Arc<Self>,
        friend_public_key: &str,
        ram_mb: Option<u32>,
        manifest_hash: &str,
        accept_unknown: bool,
    ) -> Result<(), String> {
        self.check_friend(friend_public_key)?;
        let ram_mb = ram_mb.unwrap_or(core_lib::instance::RAM_DEFAULT);
        if ram_mb != core_lib::instance::RAM_DEFAULT
            && !(core_lib::instance::MIN_RAM_MB..=core_lib::instance::MAX_RAM_MB).contains(&ram_mb)
        {
            return Err("mémoire invalide".into());
        }
        self.start_transfer(
            PackSource::Friend(friend_public_key.to_string()),
            ram_mb,
            manifest_hash,
            accept_unknown,
            None,
        )
        .await
    }

    /// Démarre le transfert du plan montré (`manifest_hash`) depuis `src` : réception, instance invitée, installation,
    /// puis `finish` s'il y en a une. Progression et issue par `transfer://progress`.
    pub(crate) async fn start_transfer(
        self: &Arc<Self>,
        src: PackSource,
        ram_mb: u32,
        manifest_hash: &str,
        accept_unknown: bool,
        finish: Option<Finish>,
    ) -> Result<(), String> {
        if lock(&self.join).is_some() {
            return Err("un transfert est déjà en cours".into());
        }
        let friend_public_key = src.key();
        let (hm, plan) = self.host_plan(&src).await?;
        // Fichiers déjà acceptés AVANT ce « Rejoindre » : ne sont plus signalés après l'installation.
        let mut trusted_before: std::collections::HashSet<String> = hm
            .manifest
            .files
            .iter()
            .filter(|f| self.trusted_mods.contains(&f.sha256))
            .map(|f| f.sha256.clone())
            .collect();
        self.check_consent(&src, &hm, manifest_hash, accept_unknown)?;
        // Jars dispensés d'accord par la confiance en cet ami : pas signalés non plus après l'installation.
        if self.friend_trusts_mods(friend_public_key) {
            if let Some(p) = lock(&self.pending_trust).get(&src.slot()) {
                trusted_before.extend(p.friend_jars.iter().cloned());
            }
        }
        let control = Arc::new(TransferControl::default());
        let last = Arc::new(Mutex::new(None));
        {
            let mut j = lock(&self.join);
            if j.is_some() {
                return Err("un transfert est déjà en cours".into());
            }
            *j = Some(JoinSession { control: control.clone(), last: last.clone() });
        }
        *lock(&self.last_join_instance) = None;
        let me = self.clone();
        let (l2, me2) = (last.clone(), self.clone());
        // Les phases terminales (Done/Failed) de la réception ne sont pas les nôtres : l'installation suit.
        let cb: ProgressFn = Arc::new(move |mut p| {
            match p.phase {
                TransferPhase::Failed => return,
                TransferPhase::Done => p.phase = TransferPhase::Verifying,
                _ => {}
            }
            *lock(&l2) = Some(p.clone());
            me2.emit_event("transfer://progress", &p);
        });
        tokio::spawn(async move {
            me.emit_event("transfer://progress", &progress(TransferPhase::Preparing));
            let received = finish.as_ref().map(|_| hm.manifest.clone());
            let mut outcome = me.run_join(&src, hm, plan, cb, control, &last, &trusted_before).await;
            if let (Ok(()), Some(finish), Some(m)) = (&outcome, finish, received) {
                let id = lock(&me.last_join_instance).clone().unwrap_or_default();
                outcome = finish(me.clone(), id, m).await;
            }
            // RAM choisie avant de rejoindre (aussi pour une instance invitée réutilisée : même ami, même pack).
            if outcome.is_ok() {
                if let Some(id) = lock(&me.last_join_instance).clone() {
                    let _ = me.instances.update_ram(&id, ram_mb);
                }
            }
            let last_p = lock(&last).clone();
            match outcome {
                Ok(()) => {
                    let base = last_p.unwrap_or_else(|| progress(TransferPhase::Done));
                    me.emit_event(
                        "transfer://progress",
                        &TransferProgress { phase: TransferPhase::Done, speed_bps: 0, error: None, ..base },
                    );
                }
                Err(msg) => me.emit_event("transfer://progress", &failed(msg, last_p)),
            }
            *lock(&me.join) = None;
        });
        Ok(())
    }

    /// Réception, instance invitée, installation du loader/Java. Erreur = message d'échec affichable.
    #[allow(clippy::too_many_arguments)]
    async fn run_join(
        &self,
        src: &PackSource,
        hm: HostManifest,
        plan: Plan,
        cb: ProgressFn,
        control: Arc<TransferControl>,
        last: &Arc<Mutex<Option<TransferProgress>>>,
        trusted_before: &std::collections::HashSet<String>,
    ) -> Result<(), String> {
        let key = src.key();
        let manifest = hm.manifest;
        let mh = core_lib::manifest::manifest_hash(&manifest);
        let id = format!("{}-{}", &key[..16], &mh[..16]);
        let (plan_bytes, plan_files) = (plan.to_receive_bytes, plan.to_receive.len() as u32);
        let res = self.backend().receive_files(key.to_string(), id.clone(), plan, cb.clone(), control.clone()).await;
        if control.is_cancelled() {
            return Err(failure_message(&Error::Cancelled, Stage::Receive));
        }
        res.map_err(|e| {
            self.join_fail(
                "Réception des fichiers",
                &format!("{} fichier(s) du plan", manifest.files.len()),
                &e,
                Stage::Receive,
            )
        })?;
        // Filet : un objet que l'index croit présent mais absent du disque est purgé puis re-reçu UNE fois.
        let missing = compute_plan(&manifest, &DiskCache { index: &self.store, root: &self.paths.store })
            .map_err(|e| self.join_fail("Contrôle du cache", "plan après réception", &e, Stage::Install))?;
        if missing.to_receive_count > 0 {
            tracing::warn!(
                "join : {} objet(s) manquant(s) dans le cache après réception, nouvelle réception",
                missing.to_receive_count
            );
            // Seconde passe rapportée au premier plan : la barre ne repart pas de zéro (crate::join_progress).
            let shown = crate::join_progress::Shown::from_last(lock(last).as_ref(), plan_bytes, plan_files);
            let first_cb = cb.clone();
            let cb2: ProgressFn = Arc::new(move |p| first_cb(crate::join_progress::continue_from(p, shown)));
            let again =
                self.backend().receive_files(key.to_string(), format!("{id}-r"), missing, cb2, control.clone()).await;
            if control.is_cancelled() {
                return Err(failure_message(&Error::Cancelled, Stage::Receive));
            }
            again.map_err(|e| {
                self.join_fail("Réception des fichiers (reprise)", "objets manquants du cache", &e, Stage::Receive)
            })?;
        }

        let phase = |ph: TransferPhase| {
            let base = lock(last).clone().unwrap_or_else(|| progress(ph));
            self.emit_event("transfer://progress", &TransferProgress { phase: ph, ..base });
        };
        phase(TransferPhase::Verifying);
        let host_label = match src {
            PackSource::Member { label, .. } => label.clone(),
            PackSource::Friend(_) => {
                self.friends.get_friend(key).ok().flatten().map(|f| f.name).unwrap_or_else(|| "ami".into())
            }
        };
        let inst = guest::create_guest_instance_from_host(
            &self.instances,
            &manifest,
            &host_label,
            key,
            &self.paths.store,
            &self.store,
        )
        .map_err(|e| {
            self.join_fail(
                "Création de l'instance invitée",
                &format!("monde {:?}, minecraft {}", manifest.name, manifest.minecraft),
                &e,
                Stage::Install,
            )
        })?;
        if let Err(e) = guest::install_manifest_files(&self.instances, &inst, &manifest, &self.paths.store, &self.store)
        {
            let _ = guest::remove_guest_instance(&self.instances, &inst.id, &self.store);
            return Err(self.join_fail(
                "Installation des fichiers",
                &format!("instance {}, {} fichier(s) du manifeste", inst.id, manifest.files.len()),
                &e,
                Stage::Install,
            ));
        }
        // Touches et options du joueur : reprises de sa précédente instance invitée de ce modpack (sinon remises à zéro).
        match core_lib::guest_settings::carry_personal_settings(&self.instances, &inst.id, key, &manifest) {
            Ok(Some(from)) => tracing::info!("join : réglages personnels repris de l'instance {from}"),
            Ok(None) => {}
            Err(e) => tracing::warn!("join : réglages personnels non repris ({e})"),
        }
        // Avertissement fiable : sha1 locaux des jars reçus, côté invité.
        if let Ok(gd) = self.instances.game_dir(&inst.id) {
            let unknown = self.backend().find_unknown_mods(manifest.files.clone(), gd).await;
            // Les mods acceptés lors d'un « Rejoindre » précédent ne sont plus signalés (ceux de celui-ci, si).
            let unknown: Vec<String> = unknown
                .into_iter()
                .filter(|p| !manifest.files.iter().any(|f| &f.path == p && trusted_before.contains(&f.sha256)))
                .collect();
            self.emit_event(
                "transfer://unknown_mods",
                &serde_json::json!({ "instance_id": inst.id, "unknown_mods": unknown }),
            );
        }
        if !self.skip_game_install.load(Ordering::SeqCst) {
            phase(TransferPhase::Launching);
            let java = crate::install::JavaSetting::global(lock(&self.settings).java_path.clone());
            let prog: crate::install::Progress = Arc::new(|_| {});
            if let Err(e) = crate::install::ensure_game(&self.paths, &inst, java, prog).await {
                let _ = guest::remove_guest_instance(&self.instances, &inst.id, &self.store);
                return Err(self.join_fail(
                    "Installation du jeu (loader, Java)",
                    &format!("instance {}, minecraft {}", inst.id, inst.minecraft),
                    &e,
                    Stage::Install,
                ));
            }
        }
        *lock(&self.last_join_instance) = Some(inst.id.clone());
        Ok(())
    }

    /// Invité : ouvre le tunnel vers le monde de l'ami et renvoie le port local à donner à Minecraft
    /// (« Connexion directe » 127.0.0.1:port). Un seul tunnel à la fois : le précédent est fermé.
    pub async fn join_open_tunnel(&self, friend_public_key: &str) -> Result<u16, String> {
        self.check_friend(friend_public_key)?;
        let port = self.backend().join_open_tunnel(friend_public_key.to_string()).await.map_err(|e| sanitize(&e))?;
        crate::test_hooks::set_guest_tunnel_port(port);
        Ok(port)
    }

    pub async fn join_close_tunnel(&self) {
        self.backend().join_close_tunnel().await;
        crate::test_hooks::set_guest_tunnel_port(0);
    }

    /// Invité : « Rejoindre et jouer ». Ouvre le tunnel vers le monde de l'ami puis lance l'instance invitée avec
    /// connexion automatique à `127.0.0.1:<port du tunnel>`. Le tunnel est refermé à la fin du jeu (ou si le lancement échoue).
    pub async fn join_play(self: &Arc<Self>, friend_public_key: &str, instance_id: &str) -> Result<(), String> {
        self.check_friend(friend_public_key)?;
        if !crate::commands_instances::valid_id(instance_id) {
            return Err("identifiant d'instance invalide".into());
        }
        self.instances.get(instance_id).map_err(|e| user_msg(&e))?;
        if lock(&self.game).is_some() {
            return Err("une partie est déjà en cours de préparation ou de jeu".into());
        }
        let port = self.join_open_tunnel(friend_public_key).await?;
        if let Err(e) = self.launch_with(instance_id, Some(("127.0.0.1".to_string(), port))).await {
            self.join_close_tunnel().await;
            return Err(e);
        }
        Ok(())
    }

    fn with_session<R>(&self, f: impl FnOnce(&JoinSession) -> R) -> Result<R, String> {
        lock(&self.join).as_ref().map(f).ok_or_else(|| "aucun transfert en cours".to_string())
    }

    pub fn join_pause(&self) -> Result<(), String> {
        let last = self.with_session(|s| {
            s.control.pause();
            lock(&s.last).clone()
        })?;
        let p = TransferProgress {
            phase: TransferPhase::Paused,
            ..last.unwrap_or_else(|| progress(TransferPhase::Paused))
        };
        self.emit_event("transfer://progress", &p);
        Ok(())
    }

    pub fn join_resume(&self) -> Result<(), String> {
        let last = self.with_session(|s| {
            s.control.resume();
            lock(&s.last).clone()
        })?;
        let p = TransferProgress {
            phase: TransferPhase::Receiving,
            ..last.unwrap_or_else(|| progress(TransferPhase::Receiving))
        };
        self.emit_event("transfer://progress", &p);
        Ok(())
    }

    pub fn join_cancel(&self) -> Result<(), String> {
        self.with_session(|s| s.control.cancel())
    }
}

/// Plan du « Rejoindre » d'un ami : manifeste, fichiers à recevoir, fichiers à accepter et hash du manifeste montré.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn join_plan(state: State<'_, Arc<AppState>>, friend_public_key: String) -> Result<JoinPlan, String> {
    state.join_plan(&friend_public_key).await
}

/// Démarre le transfert du plan montré (`manifest_hash`) ; `accept_unknown` exigé s'il y a des fichiers à accepter. Progression par `transfer://progress`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn join_start(
    state: State<'_, Arc<AppState>>,
    friend_public_key: String,
    ram_mb: Option<u32>,
    manifest_hash: String,
    accept_unknown: Option<bool>,
) -> Result<(), String> {
    state.inner().join_start(&friend_public_key, ram_mb, &manifest_hash, accept_unknown.unwrap_or(false)).await
}

/// Met le transfert en pause.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn join_pause(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.join_pause()
}

/// Reprend le transfert.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn join_resume(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.join_resume()
}

/// Annule le transfert.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn join_cancel(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.join_cancel()
}

/// Ouvre un tunnel local vers le monde LAN de l'ami ; renvoie le port de `127.0.0.1`. Un seul tunnel à la fois.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn join_open_tunnel(state: State<'_, Arc<AppState>>, friend_public_key: String) -> Result<u16, String> {
    state.join_open_tunnel(&friend_public_key).await
}

/// Ouvre le tunnel, lance l'instance invitée avec connexion automatique, referme le tunnel à la fin du jeu. `instance_id` vide : l'instance du dernier transfert.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn join_play(
    state: State<'_, Arc<AppState>>,
    friend_public_key: String,
    instance_id: String,
) -> Result<(), String> {
    // Vide = l'instance invitée que le dernier transfert vient de préparer (elle n'apparaît pas dans `instances_list`).
    let id = if instance_id.is_empty() {
        lock(&state.last_join_instance).clone().ok_or("la préparation du monde de l'ami a échoué")?
    } else {
        instance_id
    };
    state.inner().join_play(&friend_public_key, &id).await
}

/// Ferme le tunnel invité.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn join_close_tunnel(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    state.join_close_tunnel().await;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{HostManifest, ProgressFn, TransferControl};
    use crate::state::test_support::test_state;
    use core_lib::types::{Friend, TrustLevel};
    use std::sync::Arc;

    #[tokio::test]
    async fn ami_inconnu_et_backend_indisponible() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        assert!(st.join_plan("zz").await.unwrap_err().contains("inconnu"));
        let key = "a".repeat(64);
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Bob".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        assert!(st.join_plan(&key).await.unwrap_err().contains("pas encore disponible"));
        assert!(st.join_start(&key, None, &"0".repeat(64), true).await.is_err());
        assert!(st.join_pause().unwrap_err().contains("aucun transfert"));
        assert!(st.join_cancel().is_err());
    }

    /// Hôte simulé pour S1 : un jar sans sha1 (donc non vérifié) et un script KubeJS ; le manifeste peut changer.
    pub(crate) struct ConsentBackend(pub(crate) std::sync::Mutex<core_lib::types::Manifest>);
    impl crate::p2p_backend::P2pBackend for ConsentBackend {
        fn presence(&self, _k: &str) -> core_lib::types::Presence {
            core_lib::types::Presence::Online
        }
        fn send_request(
            &self,
            _t: p2p_lib::friend_code::FriendCodePayload,
            _n: String,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<core_lib::types::VerifyCode, String>> {
            Box::pin(async { Err("non".into()) })
        }
        fn fetch_manifest(&self, _k: String) -> crate::p2p_backend::BoxFuture<'_, Result<HostManifest, String>> {
            let manifest = self.0.lock().unwrap().clone();
            Box::pin(async move { Ok(HostManifest { manifest }) })
        }
        fn find_unknown_from_manifest(
            &self,
            files: Vec<core_lib::types::ManifestFile>,
        ) -> crate::p2p_backend::BoxFuture<'_, core_lib::unknown_mods::UnknownReport> {
            // Comme `core_lib::unknown_mods::find_unknown_from_manifest` : un jar sans sha1 est « non vérifié ».
            let unchecked =
                files.iter().filter(|f| f.path.ends_with(".jar") && f.sha1.is_none()).map(|f| f.path.clone()).collect();
            Box::pin(async move { core_lib::unknown_mods::UnknownReport { unchecked, ..Default::default() } })
        }
        fn receive_files(
            &self,
            _k: String,
            _i: String,
            _p: p2p_lib::transfer::plan::Plan,
            _pr: ProgressFn,
            _c: Arc<TransferControl>,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<(), core_lib::types::Error>> {
            Box::pin(async { Err(core_lib::types::Error::Cancelled) })
        }
    }

    pub(crate) fn consent_manifest() -> core_lib::types::Manifest {
        use core_lib::types::{Loader, LoaderSpec, ManifestFile};
        let f = |path: &str, c: &str| ManifestFile {
            path: path.into(),
            size: 3,
            sha256: c.repeat(64),
            sha1: None,
            cf_fingerprint: None,
        };
        core_lib::types::Manifest {
            name: "Pack".into(),
            minecraft: "1.21.1".into(),
            loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.0".into() },
            java_major: 21,
            files: vec![f("mods/sans-sha1.jar", "a"), f("kubejs/server_scripts/x.js", "b"), f("config/c.toml", "c")],
        }
    }

    /// S1 (T2) : un jar sans sha1 et un script KubeJS demandent l'accord, vérifié côté Rust ; `join_start` refuse un
    /// manifeste différent de celui montré.
    #[tokio::test]
    async fn consentement_verifie_cote_rust() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let key = "c".repeat(64);
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Bob".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        let be = Arc::new(ConsentBackend(std::sync::Mutex::new(consent_manifest())));
        st.set_backend(be.clone());

        let plan = st.join_plan(&key).await.unwrap();
        assert_eq!(plan.unknown_unchecked, ["mods/sans-sha1.jar"]);
        assert_eq!(plan.unknown_scripts, ["kubejs/server_scripts/x.js"]);
        assert!(plan.unknown_trusted.is_empty());
        assert_eq!(plan.manifest_hash, core_lib::manifest::manifest_hash(&consent_manifest()));

        // Sans la case cochée : refus, quel que soit l'appelant (bouton, panneau en jeu, appel direct).
        let e = st.join_start(&key, None, &plan.manifest_hash, false).await.unwrap_err();
        assert!(e.contains("accord"), "{e}");
        // Hash d'un autre manifeste : refus.
        let e = st.join_start(&key, None, &"0".repeat(64), true).await.unwrap_err();
        assert!(e.contains("changé"), "{e}");
        // L'hôte change son manifeste après l'affichage du plan : refus, même avec la case cochée.
        be.0.lock().unwrap().files.push(core_lib::types::ManifestFile {
            path: "mods/ajout.jar".into(),
            size: 3,
            sha256: "d".repeat(64),
            sha1: None,
            cf_fingerprint: None,
        });
        let e = st.join_start(&key, None, &plan.manifest_hash, true).await.unwrap_err();
        assert!(e.contains("changé"), "{e}");
        assert!(!st.trusted_mods.contains(&"a".repeat(64)), "rien n'est accepté sur un refus");
        *be.0.lock().unwrap() = consent_manifest();

        // Case cochée, même manifeste : accepté et mémorisé.
        st.join_start(&key, None, &plan.manifest_hash, true).await.unwrap();
        assert!(st.trusted_mods.contains(&"a".repeat(64)) && st.trusted_mods.contains(&"b".repeat(64)));
        assert!(!st.trusted_mods.contains(&"c".repeat(64)), "une config n'est pas un fichier à accepter");
        let again = st.join_plan(&key).await.unwrap();
        assert!(again.unknown_unchecked.is_empty() && again.unknown_scripts.is_empty());
        assert_eq!(again.unknown_trusted.len(), 2);
    }

    /// Avertissements : disque (marge de 1 Gio) puis compte hors ligne, dans cet ordre ; jamais bloquants.
    #[test]
    fn avertissements_du_plan() {
        use super::{join_warnings, JoinWarning};
        use core_lib::types::Profile;
        const GIB: u64 = 1 << 30;
        let off = Profile::Offline { name: "Notch".into(), uuid: "u".into() };
        let on = Profile::Online { name: "Notch".into(), uuid: "u".into() };
        assert_eq!(
            join_warnings(3 * GIB, Some(GIB), Some(&off)),
            [JoinWarning::Disk { need: 4 * GIB, free: GIB }, JoinWarning::OfflineAccount]
        );
        assert!(join_warnings(3 * GIB, Some(10 * GIB), Some(&on)).is_empty());
        assert!(join_warnings(3 * GIB, None, None).is_empty(), "mesure inconnue et aucun compte : aucun avertissement");
        assert_eq!(join_warnings(0, Some(0), Some(&off)), [JoinWarning::OfflineAccount]);
        // Format sur le fil : `kind` en snake_case.
        assert_eq!(
            serde_json::to_value(JoinWarning::Disk { need: 2, free: 1 }).unwrap(),
            serde_json::json!({"kind": "disk", "need": 2, "free": 1})
        );
        assert_eq!(
            serde_json::to_value(JoinWarning::OfflineAccount).unwrap(),
            serde_json::json!({"kind": "offline_account"})
        );
    }

    /// `join_plan` avertit d'un compte hors ligne actif (lu depuis le fichier des comptes), pas d'un compte absent.
    #[tokio::test]
    async fn join_plan_avertit_du_compte_hors_ligne() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let key = "e".repeat(64);
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Bob".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        st.set_backend(Arc::new(ConsentBackend(std::sync::Mutex::new(consent_manifest()))));
        let plan = st.join_plan(&key).await.unwrap();
        assert!(!plan.warnings.contains(&super::JoinWarning::OfflineAccount));
        st.auth_offline_login("Notch").unwrap();
        let plan = st.join_plan(&key).await.unwrap();
        assert!(plan.warnings.contains(&super::JoinWarning::OfflineAccount), "{:?}", plan.warnings);
        // Au redémarrage la mémoire est vide : le fichier des comptes fait foi.
        *crate::state::lock(&st.profile) = None;
        assert!(st.join_plan(&key).await.unwrap().warnings.contains(&super::JoinWarning::OfflineAccount));
    }

    fn add_bob(st: &crate::state::AppState, key: &str, trust: TrustLevel) {
        st.friends.add_friend(&Friend { public_key: key.into(), name: "Bob".into(), trust, added_at: 1 }).unwrap();
    }

    /// Même manifeste, sans le script KubeJS : il ne reste que le jar non vérifié.
    fn jar_only_manifest() -> core_lib::types::Manifest {
        let mut m = consent_manifest();
        m.files.retain(|f| !f.path.starts_with("kubejs/"));
        m
    }

    /// #208 : un ami « Installer ses mods sans me demander » dispense d'accord ses jars inconnus ou non vérifiés, sans
    /// rien écrire dans `trusted_mods` (la confiance ne fuit pas vers les autres amis) ; un ami « demander » reste inchangé.
    #[tokio::test]
    async fn ami_de_confiance_dispense_les_jars_seulement() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let (bob, carl) = ("c".repeat(64), "e".repeat(64));
        add_bob(&st, &bob, TrustLevel::Always);
        add_bob(&st, &carl, TrustLevel::Ask);
        let be = Arc::new(ConsentBackend(std::sync::Mutex::new(jar_only_manifest())));
        st.set_backend(be.clone());

        // Autre ami « demander », même fichier : l'accord reste exigé.
        let plan = st.join_plan(&carl).await.unwrap();
        assert_eq!(plan.unknown_unchecked, ["mods/sans-sha1.jar"]);
        assert!(plan.unknown_friend_trusted.is_empty());
        assert!(st.join_start(&carl, None, &plan.manifest_hash, false).await.unwrap_err().contains("accord"));

        // Ami de confiance : plus rien à accepter, le départ passe sans la case.
        let plan = st.join_plan(&bob).await.unwrap();
        assert!(plan.unknown_mods.is_empty() && plan.unknown_unchecked.is_empty() && plan.unknown_scripts.is_empty());
        assert_eq!(plan.unknown_friend_trusted, ["mods/sans-sha1.jar"]);
        assert!(plan.unknown_trusted.is_empty());
        st.join_start(&bob, None, &plan.manifest_hash, false).await.unwrap();
        assert!(!st.trusted_mods.contains(&"a".repeat(64)), "la confiance ami n'est pas une acceptation par contenu");
        // L'autre ami demande toujours.
        let plan = st.join_plan(&carl).await.unwrap();
        assert_eq!(plan.unknown_unchecked, ["mods/sans-sha1.jar"]);
        assert!(st.join_start(&carl, None, &plan.manifest_hash, false).await.is_err());
    }

    /// Les scripts KubeJS demandent toujours l'accord, même d'un ami de confiance ; ses jars, non.
    #[tokio::test]
    async fn ami_de_confiance_les_scripts_demandent_toujours() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let bob = "c".repeat(64);
        add_bob(&st, &bob, TrustLevel::Always);
        st.set_backend(Arc::new(ConsentBackend(std::sync::Mutex::new(consent_manifest()))));
        let plan = st.join_plan(&bob).await.unwrap();
        assert_eq!(plan.unknown_scripts, ["kubejs/server_scripts/x.js"]);
        assert_eq!(plan.unknown_friend_trusted, ["mods/sans-sha1.jar"]);
        assert!(plan.unknown_unchecked.is_empty());
        let e = st.join_start(&bob, None, &plan.manifest_hash, false).await.unwrap_err();
        assert!(e.contains("accord"), "{e}");
        // Avec la case : seul le script est mémorisé, pas le jar de l'ami.
        st.join_start(&bob, None, &plan.manifest_hash, true).await.unwrap();
        assert!(st.trusted_mods.contains(&"b".repeat(64)));
        assert!(!st.trusted_mods.contains(&"a".repeat(64)));
    }

    /// Confiance retirée entre le plan et le départ : l'accord est redemandé (relu côté Rust, pas repris du plan).
    #[tokio::test]
    async fn confiance_retiree_entre_plan_et_depart() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let bob = "c".repeat(64);
        add_bob(&st, &bob, TrustLevel::Always);
        st.set_backend(Arc::new(ConsentBackend(std::sync::Mutex::new(jar_only_manifest()))));
        let plan = st.join_plan(&bob).await.unwrap();
        st.friends.set_trust(&bob, TrustLevel::Ask).unwrap();
        let e = st.join_start(&bob, None, &plan.manifest_hash, false).await.unwrap_err();
        assert!(e.contains("accord"), "{e}");
        // Un nouveau plan montre la case.
        let plan = st.join_plan(&bob).await.unwrap();
        assert_eq!(plan.unknown_unchecked, ["mods/sans-sha1.jar"]);
        assert!(plan.unknown_friend_trusted.is_empty());
    }

    struct TunnelBackend;
    impl crate::p2p_backend::P2pBackend for TunnelBackend {
        fn presence(&self, _k: &str) -> core_lib::types::Presence {
            core_lib::types::Presence::Offline
        }
        fn send_request(
            &self,
            _t: p2p_lib::friend_code::FriendCodePayload,
            _n: String,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<core_lib::types::VerifyCode, String>> {
            Box::pin(async { Err("non".into()) })
        }
        fn fetch_manifest(&self, _k: String) -> crate::p2p_backend::BoxFuture<'_, Result<HostManifest, String>> {
            Box::pin(async { Err("non".into()) })
        }
        fn receive_files(
            &self,
            _k: String,
            _i: String,
            _p: p2p_lib::transfer::plan::Plan,
            _pr: ProgressFn,
            _c: Arc<TransferControl>,
        ) -> crate::p2p_backend::BoxFuture<'_, Result<(), core_lib::types::Error>> {
            Box::pin(async { Ok(()) })
        }
        fn join_open_tunnel(&self, _k: String) -> crate::p2p_backend::BoxFuture<'_, Result<u16, String>> {
            Box::pin(async { Ok(40001) })
        }
    }

    #[tokio::test]
    async fn tunnel_invite_port_distinct_du_port_hote() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let key = "b".repeat(64);
        // Ami inconnu et réseau indisponible : refus clairs.
        assert!(st.join_open_tunnel(&key).await.unwrap_err().contains("inconnu"));
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Bob".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        assert!(st.join_open_tunnel(&key).await.unwrap_err().contains("pas encore disponible"));
        st.set_backend(Arc::new(TunnelBackend));
        let host_before = st.test_state_info().tunnel_port;
        assert_eq!(st.join_open_tunnel(&key).await.unwrap(), 40001);
        let info = st.test_state_info();
        assert_eq!(info.guest_tunnel_port, 40001);
        assert_eq!(info.tunnel_port, host_before, "le port du monde hôte n'est pas touché");
        st.join_close_tunnel().await;
        assert_eq!(st.test_state_info().guest_tunnel_port, 0);
    }

    #[tokio::test]
    async fn join_play_refus_avant_tunnel_et_fermeture_si_lancement_echoue() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let key = "c".repeat(64);
        assert!(st.join_play("zz", "x").await.unwrap_err().contains("inconnu"));
        st.friends
            .add_friend(&Friend { public_key: key.clone(), name: "Bob".into(), trust: TrustLevel::Ask, added_at: 1 })
            .unwrap();
        assert!(st.join_play(&key, "../x").await.unwrap_err().contains("invalide"));
        assert!(st.join_play(&key, "inconnue").await.is_err());
        st.set_backend(Arc::new(TunnelBackend));
        let inst = st
            .instances
            .create(
                "Inv",
                "1.21.1",
                core_lib::types::LoaderSpec { loader: core_lib::types::Loader::Vanilla, version: String::new() },
                2048,
            )
            .unwrap();
        // Pas de profil connecté : le lancement est refusé, le tunnel ouvert est refermé.
        assert!(st.join_play(&key, &inst.id).await.unwrap_err().contains("connectez-vous"));
        assert_eq!(st.test_state_info().guest_tunnel_port, 0);
    }

    #[test]
    fn messages_d_echec_reconnaissables() {
        use super::{failure_message, technical_details, utc_now, Stage};
        let d = technical_details(
            "Installation des fichiers",
            "mods/x.jar",
            &Error::NotFound("mods/x.jar absent du cache".into()),
        );
        assert!(
            d.contains("étape : Installation des fichiers") && d.contains("mods/x.jar") && d.contains("NotFound"),
            "{d}"
        );
        let t = utc_now();
        assert!(t.len() == 23 && t.ends_with("UTC") && t.starts_with("20"), "{t}");
        use core_lib::types::Error;
        let full = Error::Io(std::io::Error::from(std::io::ErrorKind::StorageFull));
        assert!(failure_message(&full, Stage::Receive).contains("disque plein"));
        assert!(failure_message(&Error::Io(std::io::Error::from_raw_os_error(112)), Stage::Receive)
            .contains("disque plein"));
        let bad = Error::Integrity { expected: "a".into(), actual: "b".into() };
        assert!(failure_message(&bad, Stage::Receive).contains("fichier corrompu"));
        assert!(failure_message(&Error::Network("x".into()), Stage::Receive).contains("l'ami s'est déconnecté"));
        assert!(!failure_message(&Error::Network("x".into()), Stage::Install).contains("l'ami"));
        assert!(failure_message(&Error::NotFound("Java 21 introuvable".into()), Stage::Install)
            .contains("Java introuvable"));
    }
}
