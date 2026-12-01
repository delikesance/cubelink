//! Transfert du « Rejoindre » : démarrage, réception des fichiers, instance invitée et installation du jeu.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use core_lib::guest;
use core_lib::types::{Error, Manifest, TransferPhase, TransferProgress};
use p2p_lib::transfer::plan::{compute_plan, DiskCache, Plan};

use super::failure::{failed, failure_message, progress, Stage};
use super::types::{Finish, PackSource};
use crate::p2p_backend::{HostManifest, ProgressFn, TransferControl};
use crate::state::{lock, AppState, JoinSession};
use core_lib::types::Instance;

impl AppState {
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
    pub(super) async fn run_join(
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
        self.receive_all(key, &manifest, plan, cb, &control, last).await?;

        let phase = |ph: TransferPhase| {
            let base = lock(last).clone().unwrap_or_else(|| progress(ph));
            self.emit_event("transfer://progress", &TransferProgress { phase: ph, ..base });
        };
        phase(TransferPhase::Verifying);
        let inst = self.create_guest_instance(src, &manifest)?;
        self.warn_unknown_mods(&inst, &manifest, trusted_before).await;
        if !self.skip_game_install.load(Ordering::SeqCst) {
            phase(TransferPhase::Launching);
            self.install_game(&inst).await?;
        }
        *lock(&self.last_join_instance) = Some(inst.id.clone());
        Ok(())
    }

    /// Reçoit les fichiers du plan, puis une seconde fois ceux que le cache a perdus en route.
    async fn receive_all(
        &self,
        key: &str,
        manifest: &Manifest,
        plan: Plan,
        cb: ProgressFn,
        control: &Arc<TransferControl>,
        last: &Arc<Mutex<Option<TransferProgress>>>,
    ) -> Result<(), String> {
        let mh = core_lib::manifest::manifest_hash(manifest);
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
        let missing = compute_plan(manifest, &DiskCache { index: &self.store, root: &self.paths.store })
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
        Ok(())
    }

    /// Crée l'instance invitée depuis le manifeste et y installe les fichiers reçus.
    fn create_guest_instance(&self, src: &PackSource, manifest: &Manifest) -> Result<Instance, String> {
        let key = src.key();
        let host_label = match src {
            PackSource::Member { label, .. } => label.clone(),
            PackSource::Friend(_) => {
                self.friends.get_friend(key).ok().flatten().map(|f| f.name).unwrap_or_else(|| "ami".into())
            }
        };
        let inst = guest::create_guest_instance_from_host(
            &self.instances,
            manifest,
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
        if let Err(e) = guest::install_manifest_files(&self.instances, &inst, manifest, &self.paths.store, &self.store)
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
        match core_lib::guest_settings::carry_personal_settings(&self.instances, &inst.id, key, manifest) {
            Ok(Some(from)) => tracing::info!("join : réglages personnels repris de l'instance {from}"),
            Ok(None) => {}
            Err(e) => tracing::warn!("join : réglages personnels non repris ({e})"),
        }
        Ok(inst)
    }

    /// Avertissement fiable : sha1 locaux des jars reçus, côté invité.
    async fn warn_unknown_mods(
        &self,
        inst: &Instance,
        manifest: &Manifest,
        trusted_before: &std::collections::HashSet<String>,
    ) {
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
    }

    /// Installe le jeu de l'instance invitée (loader, Java) ; en cas d'échec, l'instance est retirée.
    async fn install_game(&self, inst: &Instance) -> Result<(), String> {
        let java = crate::install::JavaSetting::global(lock(&self.settings).java_path.clone());
        let prog: crate::install::Progress = Arc::new(|_| {});
        if let Err(e) = crate::install::ensure_game(&self.paths, inst, java, prog).await {
            let _ = guest::remove_guest_instance(&self.instances, &inst.id, &self.store);
            return Err(self.join_fail(
                "Installation du jeu (loader, Java)",
                &format!("instance {}, minecraft {}", inst.id, inst.minecraft),
                &e,
                Stage::Install,
            ));
        }
        Ok(())
    }
}
