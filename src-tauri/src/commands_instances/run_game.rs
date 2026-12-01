//! Exécution du jeu : lancement de la JVM (une relance sans agent si l'agent la fait planter), puis suivi de ses événements.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use core_lib::launch_args::{build_command, LaunchSpec};
use core_lib::launch_run::{self, LaunchEvent, LaunchPhase};
use core_lib::mojang::libraries::{Arch, Os};
use core_lib::types::{Instance, Profile};

use super::agent::{lan_agent_arg_for, lan_map_path, with_map};
use super::launch_events::{agent_crash_marker, is_failure, state_for, AGENT_CRASH_WINDOW};
use crate::error::user_msg;
use crate::install::Prepared;
use crate::install::{ensure_game_with, JavaSetting, Progress};
use crate::state::{lock, AppState};
use core_lib::launch_run::RunningGame;
use tokio::sync::mpsc::Receiver;

impl AppState {
    /// Lance le jeu ; si l'agent LAN fait planter la JVM au chargement (erreur native impossible à attraper côté
    /// Java), relance UNE fois la même instance sans agent et désactive l'agent pour la session.
    /// Renvoie `true` si le lancement a été annulé avant le démarrage du jeu (l'événement `exited` reste à émettre).
    pub(super) async fn run_game(
        self: &Arc<Self>,
        inst: Instance,
        profile: Profile,
        token: Option<String>,
        join_server: Option<(String, u16)>,
        cancel: Arc<AtomicBool>,
    ) -> bool {
        let mut crashed = false;
        if self
            .run_game_once(inst.clone(), profile.clone(), token.clone(), join_server.clone(), &mut crashed, &cancel)
            .await
        {
            return true;
        }
        if crashed {
            self.lan_agent_off.store(true, std::sync::atomic::Ordering::SeqCst);
            tracing::warn!("LAN: l'agent a fait planter la JVM, relance sans agent");
            return self.run_game_once(inst, profile, token, join_server, &mut false, &cancel).await;
        }
        false
    }

    /// `true` : annulé pendant la préparation, avant le démarrage du jeu (rien n'a été émis : voir `run_game`).
    pub(super) async fn run_game_once(
        self: &Arc<Self>,
        inst: Instance,
        profile: Profile,
        token: Option<String>,
        join_server: Option<(String, u16)>,
        crashed: &mut bool,
        cancel: &Arc<AtomicBool>,
    ) -> bool {
        let id = inst.id.clone();
        self.emit_state(&id, LaunchPhase::Preparing, None);
        let me = self.clone();
        let pid = id.clone();
        let progress: Progress = Arc::new(move |m| me.emit_state(&pid, LaunchPhase::Preparing, Some(m)));
        let java_setting = JavaSetting::for_instance(inst.java_path.as_deref(), self.settings_get().java_path);
        let prepared = match ensure_game_with(&self.paths, &inst, java_setting, progress, cancel.clone()).await {
            Ok(p) => p,
            Err(core_lib::types::Error::Cancelled) => return true,
            Err(e) => return self.fail(&id, user_msg(&e)),
        };
        let game_dir = match self.instances.game_dir(&id) {
            Ok(d) => d,
            Err(e) => return self.fail(&id, user_msg(&e)),
        };
        // Rejoindre : l'écran d'accueil « accessibilité » d'un dossier neuf bloquerait la connexion directe.
        if join_server.is_some() {
            if let Err(e) = core_lib::instance::skip_accessibility_onboarding(&game_dir) {
                tracing::warn!("options.txt : accueil accessibilité non désactivé ({e})");
            }
        }
        // Partage / agent LAN : seulement pour nos propres instances, jamais en rejoignant un ami.
        let own = join_server.is_none()
            && self.instances.kind(&id).map(|k| k == core_lib::instance::InstanceKind::Own).unwrap_or(false);
        let java_major = core_lib::java::probe_with(&prepared.java, core_lib::java::run_java_version).map(|i| i.major);
        let agent_arg = lan_agent_arg_for(self, &inst, java_major, join_server.as_ref(), own);
        let agent_on = agent_arg.is_some();
        let lan_map = if agent_on && join_server.is_none() {
            lan_map_path(self, &inst, &prepared.version, &prepared.libs_dir).await
        } else {
            None
        };
        let spec = self.launch_spec(
            &inst,
            prepared,
            game_dir,
            profile,
            token,
            join_server.clone(),
            agent_arg,
            lan_map,
            java_major,
        );
        let mut cmd = match build_command(&spec) {
            Ok(c) => c,
            Err(e) => return self.fail(&id, user_msg(&e)),
        };
        drop(spec);
        // Essai : fenetre du jeu cachee des sa creation (jamais hors de la zone integree, voir `Stage::hide_start`).
        cmd.hide_first_window = self.stage.hide_start(crate::stage::hide_start_switch());
        let log_dir = self.paths.logs.join(&id);
        // « Annuler le lancement » arrivé pendant la dernière étape : on ne démarre pas le jeu.
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        // Le launcher se ferme (fenetre fermee pendant la preparation) : on ne demarre pas un jeu que plus rien ne suivrait.
        // `pass` est garde jusqu'a ce que le jeu soit suivi : une fermeture qui arrive entre-temps attend (voir `QuitGate`).
        let Some(pass) = self.quit.enter_spawn() else {
            self.stage.note("fermeture du launcher pendant la preparation : le jeu n'est pas demarre");
            return self.fail(&id, "Cubelink est en train de se fermer".into());
        };
        // Le jeu reste vivant (via `game_handle`) jusqu'à la fin de la boucle : le lâcher l'arrêterait.
        // Linux : un jeu de la Scene est force en X11/XWayland (Wayland natif non adoptable), voir `RunOptions::force_x11`.
        // Commande d'enrobage de l'instance (Linux : gamemoderun, mangohud...), placee devant Java.
        let run_opts = launch_run::RunOptions {
            force_x11: self.stage.force_x11(),
            wrapper: core_lib::instance::split_jvm_args(&inst.wrapper),
            ..Default::default()
        };
        let mut game = match launch_run::spawn_with(&cmd, &log_dir, run_opts).await {
            Ok(g) => g,
            Err(e) => return self.fail(&id, user_msg(&e)),
        };
        if self.quit.quitting() {
            // La fermeture est arrivee pendant le demarrage du processus : il est arrete tout de suite, avant toute fenetre.
            self.stage.note("fermeture du launcher pendant le demarrage du jeu : processus arrete");
            let _ = game.kill().await;
            return self.fail(&id, "Cubelink est en train de se fermer".into());
        }
        let Some(rx) = game.events() else {
            return self.fail(&id, "suivi du jeu indisponible".into());
        };
        let game = Arc::new(game);
        // Invité : Dynamic FPS (et autres) bride le rendu hors premier plan et retarde le quickPlay (voir `foreground`).
        #[cfg(any(windows, target_os = "linux"))]
        if join_server.is_some() {
            cubelink_host::foreground::bring_game_to_front(game.pid);
        }
        *lock(&self.game_handle) = Some((id.clone(), game.clone()));
        // Clic sur « Annuler le lancement » entre le démarrage du processus et la pose de `game_handle` : on arrête le jeu
        // tout juste lancé (la boucle ci-dessous émet `exited`).
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = game.kill().await;
        }
        self.stage.watch(game.pid);
        // A partir d'ici la fermeture du launcher sait quoi faire du jeu : rattache, elle le ferme proprement.
        drop(pass);
        self.follow_game(&id, &game, rx, own, agent_on, crashed).await
    }

    /// Arguments du lancement : chemins préparés, profil, mémoire, arguments JVM (dont l'agent LAN) et connexion directe.
    #[allow(clippy::too_many_arguments)]
    fn launch_spec(
        &self,
        inst: &Instance,
        prepared: Prepared,
        game_dir: PathBuf,
        profile: Profile,
        token: Option<String>,
        join_server: Option<(String, u16)>,
        agent_arg: Option<String>,
        lan_map: Option<PathBuf>,
        java_major: Option<u32>,
    ) -> LaunchSpec {
        let ram_mb_eff = self.launch_ram_mb(inst);
        LaunchSpec {
            java_path: prepared.java,
            game_dir,
            assets_dir: prepared.assets_dir,
            libs_dir: prepared.libs_dir,
            natives_dir: prepared.natives_dir,
            client_jar: prepared.client_jar,
            version: prepared.version,
            profile,
            access_token: token,
            version_type: "release".into(),
            ram_mb: ram_mb_eff,
            os: Os::current(),
            arch: Arch::current(),
            launcher_name: "Cubelink".into(),
            launcher_version: env!("CARGO_PKG_VERSION").into(),
            extra_jvm_args: {
                let user = core_lib::instance::split_jvm_args(&inst.jvm_args);
                let mut a = core_lib::instance::default_jvm_args(cfg!(windows), java_major, &user);
                a.extend(user);
                a.extend(agent_arg.map(|arg| match &lan_map {
                    Some(m) => with_map(arg, m),
                    None => arg,
                }));
                a
            },
            join_server,
            // Outil de test réel (e2e/14) : jamais hors mode test.
            quick_play_world: if crate::test_hooks::hooks().test_mode {
                std::env::var("CUBELINK_QUICKPLAY_WORLD").ok().filter(|w| !w.trim().is_empty())
            } else {
                None
            },
        }
    }

    /// Suit le jeu jusqu'à sa fin : journal, rideau de la zone intégrée et états du contrat. `false` : le jeu a tourné.
    async fn follow_game(
        self: &Arc<Self>,
        id: &str,
        game: &Arc<RunningGame>,
        mut rx: Receiver<LaunchEvent>,
        own: bool,
        agent_on: bool,
        crashed: &mut bool,
    ) -> bool {
        // `stage.staged()` est relu a chaque usage : un repli en cours de lancement rend sa fenetre au jeu, et tout le pilotage
        // du rideau devient alors sans objet (les appels eux-memes sont inertes hors de la zone integree).
        let mut revealed = false;
        let profile_path = self.paths.logs.join(id).join("launch-profile.json");
        let mut batch = crate::commands_game::LogBatcher::default();
        let mut tick = tokio::time::interval(crate::commands_game::LOG_FLUSH_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut finished = false;
        let mut host = own.then(|| crate::commands_host::HostAuto::start(self, id));
        let started = std::time::Instant::now();
        let mut agent_marker = false;
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    let Some(ev) = ev else { break };
                    if let LaunchEvent::Output(line) = &ev {
                        agent_marker |= agent_crash_marker(line);
                        self.stage.feed_line(line);
                        if let Some(h) = host.as_mut() {
                            h.on_line(line);
                        }
                        batch.push(line);
                        continue;
                    }
                    self.emit_logs(id, &mut batch);
                    if let LaunchEvent::Exited { code } = &ev {
                        self.stage.game_exited(*code);
                    }
                    if agent_on && agent_marker && started.elapsed() < AGENT_CRASH_WINDOW && is_failure(&ev) {
                        *crashed = true; // pas d'état d'échec visible : on relance sans agent
                        break;
                    }
                    if let Some(s) = state_for(id, &ev) {
                        finished = matches!(s.state, LaunchPhase::Exited | LaunchPhase::Failed);
                        self.emit_event("launch://state", &s);
                    }
                    if finished {
                        break;
                    }
                }
                _ = tick.tick() => {
                    self.emit_logs(id, &mut batch);
                    if !revealed && self.stage.is_ready() {
                        // le jeu est pret : la barre atteint 100 % puis les panneaux s'ecartent sur lui
                        revealed = true;
                        self.stage.mark_ready(&profile_path);
                        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                        self.stage.reveal();
                    }
                }
            }
        }
        self.emit_logs(id, &mut batch);
        if let Some(h) = host {
            h.finish().await;
        }
        if !finished && !*crashed {
            self.emit_state(id, LaunchPhase::Exited, None);
        }
        game.wait().await;
        false
    }

    fn fail(&self, id: &str, message: String) -> bool {
        self.emit_state(id, LaunchPhase::Failed, Some(message));
        false
    }
}
