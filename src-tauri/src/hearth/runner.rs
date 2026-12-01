//! Serveur dédié et lanceur de client : points d'injection du runtime.

use super::*;

/// Ce qu'il faut pour installer et lancer le serveur d'un groupe.
#[derive(Clone)]
pub struct ServerSpec {
    /// `hearth/<groupe>/server`.
    pub dir: PathBuf,
    pub minecraft: String,
    pub loader: LoaderSpec,
    /// Dossier `mods` de l'instance du groupe (les mods « client seulement » en sont retirés).
    pub mods_src: PathBuf,
    pub java_root: PathBuf,
    pub java_override: Option<PathBuf>,
    pub jar_cache: PathBuf,
    pub ram_mb: u32,
    pub accept_eula: bool,
    /// Chaque ligne de la sortie du serveur.
    pub on_line: LineSink,
    /// Étapes d'installation, en français.
    pub progress: LineSink,
}

/// Un serveur dédié en marche (réel, ou factice dans les tests).
pub trait RunningServer: Send + Sync {
    fn port(&self) -> u16;
    /// Dossier du monde que lit le serveur.
    fn world_dir(&self) -> PathBuf;
    /// `save-off` puis `save-all flush` : le monde ne bouge plus sur le disque.
    fn flush_begin(&self) -> BoxFut<'_, Result<(), String>>;
    /// `save-on`.
    fn flush_end(&self) -> BoxFut<'_, Result<(), String>>;
    /// `stop`, puis arrêt forcé après `grace`.
    fn stop(&self, grace: Duration) -> BoxFut<'_, ()>;
    /// Le serveur s'est arrêté (plantage ou `stop`) : rend son code de sortie (`-1` s'il est inconnu).
    fn wait_exit(&self) -> BoxFut<'_, i32>;
    /// Les `n` dernières lignes de la sortie du serveur (pour chercher le mod en cause après un plantage).
    fn recent_lines(&self, n: usize) -> Vec<String>;
    /// Annonce `text` aux joueurs connectés (`tellraw`). Sans effet par défaut : une annonce manquée ne bloque rien.
    fn say(&self, _text: &str) -> BoxFut<'_, ()> {
        Box::pin(async {})
    }
}

pub trait ServerRunner: Send + Sync {
    fn start(&self, spec: ServerSpec) -> BoxFut<'static, Result<Arc<dyn RunningServer>, String>>;
}

/// Serveur dédié réel : installation (Mojang, Fabric, Quilt, Forge, NeoForge) puis processus Java.
pub struct RealRunner;

struct RealServer(Arc<core_lib::hearth::server::DedicatedServer>);

/// Les futurs de `core::hearth::server` ne sont pas `Send` (un prédicat de recherche dans la sortie du serveur n'est pas
/// `Sync`) : on les attend sur un fil bloquant dédié, qui n'exige pas `Send`.
fn run_local<T: Send + 'static, F: Future<Output = T>>(f: impl FnOnce() -> F + Send + 'static) -> BoxFut<'static, T> {
    let h = tokio::runtime::Handle::current();
    Box::pin(async move {
        match tokio::task::spawn_blocking(move || h.block_on(f())).await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    })
}

impl RunningServer for RealServer {
    fn port(&self) -> u16 {
        self.0.port()
    }
    fn world_dir(&self) -> PathBuf {
        self.0.world_dir()
    }
    fn flush_begin(&self) -> BoxFut<'_, Result<(), String>> {
        let s = self.0.clone();
        run_local(move || async move {
            s.save_off().await.map_err(|e| crate::error::user_msg(&e))?;
            s.save_all_flush().await.map_err(|e| crate::error::user_msg(&e))
        })
    }
    fn flush_end(&self) -> BoxFut<'_, Result<(), String>> {
        let s = self.0.clone();
        run_local(move || async move { s.save_on().await.map_err(|e| crate::error::user_msg(&e)) })
    }
    fn stop(&self, grace: Duration) -> BoxFut<'_, ()> {
        Box::pin(async move {
            self.0.stop(grace).await;
        })
    }
    fn wait_exit(&self) -> BoxFut<'_, i32> {
        Box::pin(async move { self.0.wait_exit().await })
    }
    fn recent_lines(&self, n: usize) -> Vec<String> {
        self.0.recent_lines(n)
    }
    fn say(&self, text: &str) -> BoxFut<'_, ()> {
        let (s, text) = (self.0.clone(), text.to_string());
        run_local(move || async move {
            let _ = s.say(&text).await;
        })
    }
}

impl ServerRunner for RealRunner {
    fn start(&self, spec: ServerSpec) -> BoxFut<'static, Result<Arc<dyn RunningServer>, String>> {
        run_local(move || async move {
            let e = |e: core_lib::types::Error| crate::error::user_msg(&e);
            let installed = ServerInstaller::new()
                .install(&InstallRequest {
                    dir: spec.dir.clone(),
                    minecraft: spec.minecraft.clone(),
                    loader: spec.loader.clone(),
                    java_root: spec.java_root.clone(),
                    java_override: spec.java_override.clone(),
                    jar_cache: Some(spec.jar_cache.clone()),
                    progress: Some(spec.progress.clone()),
                })
                .await
                .map_err(e)?;
            if spec.loader.loader != core_lib::types::Loader::Vanilla {
                let (src, dst) = (spec.mods_src.clone(), spec.dir.join("mods"));
                tokio::task::spawn_blocking(move || {
                    core_lib::hearth::server::sync_server_mods(&src, &dst, &HashMap::new())
                })
                .await
                .map_err(|_| "préparation des mods du serveur interrompue".to_string())?
                .map_err(e)?;
            }
            let java = core_lib::hearth::server::resolve_java(
                &spec.java_root,
                installed.java_major,
                spec.java_override.as_deref(),
            )
            .await
            .map_err(e)?;
            let mut cfg = ServerConfig::new(spec.dir.clone(), java, spec.ram_mb);
            cfg.accept_eula = spec.accept_eula;
            cfg.on_line = Some(spec.on_line.clone());
            let server = core_lib::hearth::server::DedicatedServer::start(&cfg, &installed).await.map_err(e)?;
            Ok(Arc::new(RealServer(Arc::new(server))) as Arc<dyn RunningServer>)
        })
    }
}

/// Ouvre le jeu du joueur sur un serveur (`--quickPlayMultiplayer` vers `127.0.0.1:port`). Remplaçable dans les tests.
pub trait ClientLauncher: Send + Sync {
    fn launch(
        &self,
        st: &Arc<crate::state::AppState>,
        instance: &str,
        port: u16,
    ) -> BoxFut<'static, Result<(), String>>;
}

/// Lanceur réel : la boucle de lancement du jeu (`launch_with`).
pub struct RealLauncher;

impl ClientLauncher for RealLauncher {
    fn launch(
        &self,
        st: &Arc<crate::state::AppState>,
        instance: &str,
        port: u16,
    ) -> BoxFut<'static, Result<(), String>> {
        let (st, instance) = (st.clone(), instance.to_string());
        Box::pin(async move { st.launch_with(&instance, Some(("127.0.0.1".to_string(), port))).await })
    }
}
