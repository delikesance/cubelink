//! Tests du serveur dédié en marche (processus factice).

#[cfg(unix)]
use super::*;

#[cfg(unix)]
mod fake {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Faux « java » : ignore ses arguments et joue un serveur qui lit stdin.
    fn fake_java(dir: &Path, script: &str) -> PathBuf {
        let p = dir.join("fake-java.sh");
        std::fs::write(&p, format!("#!/bin/bash\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    const WORKING: &str = r#"
echo "[12:00:00] [main/INFO]: Starting"
echo "[12:00:01] [Server thread/INFO]: Done (1.0s)! For help, type \"help\""
while read -r line; do
  case "$line" in
    save-off) echo "[12:00:02] [Server thread/INFO]: Automatic saving is now disabled" ;;
    "save-all flush") echo "[12:00:02] [Server thread/INFO]: Saving the game (this may take a moment!)"; echo "[12:00:03] [Server thread/INFO]: Saved the game" ;;
    save-on) echo "[12:00:04] [Server thread/INFO]: Automatic saving is now enabled" ;;
    stop) echo "[12:00:05] [Server thread/INFO]: Stopping the server"; exit 0 ;;
  esac
done
"#;

    fn installed(dir: &Path) -> InstalledServer {
        InstalledServer {
            dir: dir.to_path_buf(),
            key: "vanilla-1.21.1-".into(),
            minecraft: "1.21.1".into(),
            loader_version: String::new(),
            java_major: 21,
            args: vec!["-jar".into(), "server.jar".into(), "nogui".into()],
            required_files: vec![],
        }
    }

    fn cfg(dir: &Path, java: &Path) -> ServerConfig {
        let mut c = ServerConfig::new(dir, java, 1024);
        c.accept_eula = true;
        c.ready_timeout = Duration::from_secs(20);
        c
    }

    /// Chaîne réelle : mémoire physique de cette machine -> `server_ram_mb` -> ligne de commande du processus serveur (`-Xmx`).
    #[tokio::test]
    async fn xmx_on_the_command_line_follows_the_machine_memory() {
        let phys = crate::sysmem::physical_memory_mb();
        assert!(phys.is_some_and(|p| p > 0), "mémoire physique illisible");
        for client in [2048u32, 8192, 16384] {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join("srv");
            let argv = t.path().join("argv.txt");
            let java = fake_java(t.path(), &format!("echo \"$@\" > '{}'\n{WORKING}", argv.display()));
            let mb = server_ram_mb(client, phys);
            let mut c = cfg(&dir, &java);
            c.ram_mb = mb;
            let server = DedicatedServer::start(&c, &installed(&dir)).await.unwrap();
            let line = std::fs::read_to_string(&argv).unwrap();
            assert!(line.starts_with(&format!("-Xmx{mb}M ")), "{line}");
            assert!(line.contains(" -XX:+UseG1GC "), "{line}");
            server.stop(Duration::from_secs(10)).await;
        }
    }

    #[tokio::test]
    async fn checkpoint_sequence_and_clean_stop() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert!(server.is_running());
        assert!(eula_accepted(&dir));
        let props = std::fs::read_to_string(dir.join("server.properties")).unwrap();
        assert!(props.contains(&format!("server-port={}", server.port())));
        let got = server.checkpoint(|| async { Ok::<_, Error>(42) }).await.unwrap();
        assert_eq!(got, 42);
        let log = server.recent_lines(50).join("\n");
        let (a, b, c) =
            (log.find("disabled").unwrap(), log.find("Saved the game").unwrap(), log.find("is now enabled").unwrap());
        assert!(a < b && b < c, "{log}");
        let out = server.stop(Duration::from_secs(10)).await;
        assert_eq!(out, StopOutcome { forced: false, exit_code: Some(0) });
        assert!(!server.is_running());
        // Une commande après l'arrêt échoue proprement.
        assert!(server.save_off().await.is_err());
    }

    #[tokio::test]
    async fn checkpoint_restores_saving_when_copy_fails() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        let err = server.checkpoint(|| async { Err::<(), _>(Error::Other("copie ratée".into())) }).await.unwrap_err();
        assert!(err.to_string().contains("copie ratée"));
        assert!(server.recent_lines(50).iter().any(|l| is_save_on_line(l)));
        // Même chose si la copie panique.
        let r = AssertUnwindSafe(server.checkpoint(|| async {
            panic!("boum");
            #[allow(unreachable_code)]
            Ok::<(), Error>(())
        }))
        .catch_unwind()
        .await;
        assert!(r.is_err());
        let ons = server.recent_lines(100).iter().filter(|l| is_save_on_line(l)).count();
        assert_eq!(ons, 2);
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn eula_is_required_and_stop_is_forced_after_grace() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let mut c = cfg(&dir, &java);
        c.accept_eula = false;
        assert!(matches!(DedicatedServer::start(&c, &installed(&dir)).await, Err(Error::Invalid(_))));
        assert!(!dir.join("eula.txt").exists());

        // Serveur qui ignore `stop`.
        let stubborn = fake_java(t.path(), "echo 'Done (1s)!'\nwhile true; do read -r l; sleep 0.1; done");
        let server = DedicatedServer::start(&cfg(&dir, &stubborn), &installed(&dir)).await.unwrap();
        let out = server.stop(Duration::from_millis(500)).await;
        assert!(out.forced);
        assert!(!server.is_running());
    }

    #[tokio::test]
    async fn startup_failure_reports_output_and_culprit() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(
            t.path(),
            r#"echo "[12:00:01] [main/ERROR] (FabricLoader) Could not execute entrypoint stage 'main' due to errors, provided by 'badmod'!"; exit 1"#,
        );
        let err = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("badmod"), "{msg}");
        assert!(msg.contains("code 1"), "{msg}");
    }

    /// Faux serveur qui ouvre un vrai socket TCP sur `bind:port` puis annonce `Done (` ; c'est le processus lancé par
    /// `DedicatedServer` lui-même (`exec`), comme le Java réel : le contrôle voit donc ses sockets.
    fn listening_java(dir: &Path, bind: &str, port: u16) -> PathBuf {
        let py = format!(
                "import socket,sys\ns=socket.socket()\ns.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)\ns.bind(('{bind}',{port}))\ns.listen(5)\nprint('[12:00:01] [Server thread/INFO]: Done (1s)!',flush=True)\nfor l in sys.stdin:\n    if l.strip()=='stop': sys.exit(0)\n"
            );
        std::fs::write(dir.join("listen.py"), py).unwrap();
        fake_java(dir, &format!("exec python3 {}", dir.join("listen.py").display()))
    }

    fn connectable(port: u16) -> bool {
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(500),
        )
        .is_ok()
    }

    #[tokio::test]
    async fn exposed_listener_is_noted_and_the_server_keeps_running() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        // BlueMap est installé, mais sa config n'existait pas au premier démarrage : la garde est le filet.
        std::fs::create_dir_all(dir.join("config/bluemap")).unwrap();
        std::fs::write(dir.join("config/bluemap/other.conf"), format!("port: {port}\n")).unwrap();
        let java = listening_java(t.path(), "0.0.0.0", port);
        let server =
            DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.expect("le serveur démarre quand même");
        let msg = server.exposure_note().await.expect("écoute notée");
        assert!(
            msg.starts_with(&format!("BlueMap écoute sur le port {port} de ton réseau ; le serveur continue")),
            "{msg}"
        );
        assert!(connectable(port), "le serveur tourne toujours");
        server.kill().await;
    }

    #[tokio::test]
    async fn exposed_listener_without_known_mod_is_noted_too() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        let java = listening_java(t.path(), "0.0.0.0", port);
        let server =
            DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.expect("le serveur démarre quand même");
        let msg = server.exposure_note().await.expect("écoute notée");
        assert!(msg.starts_with(&format!("Un mod du serveur écoute sur le port {port}")), "{msg}");
        assert!(connectable(port));
        server.kill().await;
    }

    #[tokio::test]
    async fn loopback_only_listener_is_accepted() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let port = free_port().unwrap();
        let java = listening_java(t.path(), "127.0.0.1", port);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert!(connectable(port));
        // Le contrôle voit bien le socket (sinon le test précédent passerait pour de mauvaises raisons).
        let all = crate::hearth::netguard::listeners_of(server.pid()).unwrap();
        assert!(all.iter().any(|l| l.port == port && crate::hearth::netguard::is_loopback(&l.addr)), "{all:?}");
        assert!(crate::hearth::netguard::audit(server.pid()).await.is_empty());
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn known_web_configs_are_bound_to_loopback_before_start() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        std::fs::create_dir_all(dir.join("config/bluemap")).unwrap();
        std::fs::create_dir_all(dir.join("config/dynmap")).unwrap();
        std::fs::write(dir.join("config/bluemap/webserver.conf"), "ip: \"0.0.0.0\"\nport: 8100\n").unwrap();
        std::fs::write(
            dir.join("config/dynmap/configuration.txt"),
            "webserver-bindaddress: 0.0.0.0\nwebserver-port: 8123\n",
        )
        .unwrap();
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("config/bluemap/webserver.conf")).unwrap(),
            "ip: \"127.0.0.1\"\nport: 8100\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config/dynmap/configuration.txt")).unwrap(),
            "webserver-bindaddress: 127.0.0.1\nwebserver-port: 8123\n"
        );
        // Squaremap et Simple Voice Chat ne sont pas installés : rien n'est créé.
        assert!(!dir.join("config/squaremap").exists() && !dir.join("config/voicechat").exists());
        server.stop(Duration::from_secs(10)).await;
    }

    #[tokio::test]
    async fn ready_timeout_kills_the_server() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), "echo 'chargement'; sleep 30");
        let mut c = cfg(&dir, &java);
        c.ready_timeout = Duration::from_millis(600);
        let err = DedicatedServer::start(&c, &installed(&dir)).await.err().unwrap();
        assert!(err.to_string().contains("pas prêt"), "{err}");
    }

    #[tokio::test]
    async fn drop_kills_the_process() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("srv");
        let java = fake_java(t.path(), WORKING);
        let server = DedicatedServer::start(&cfg(&dir, &java), &installed(&dir)).await.unwrap();
        let pid = server.pid();
        drop(server);
        for _ in 0..50 {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("le processus {pid} survit à l'abandon du serveur");
    }
}
