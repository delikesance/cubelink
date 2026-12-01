use super::*;
use crate::p2p_backend::{BoxFuture, P2pBackend, ProgressFn, TransferControl};
use crate::state::test_support::test_state;

use core_lib::types::{Error, Loader, LoaderSpec, Presence, VerifyCode};
use p2p_lib::friend_code::FriendCodePayload;
use p2p_lib::transfer::plan::Plan;
use std::sync::Mutex;

#[tokio::test]
async fn refuse_port_invalide_et_instance_inconnue() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    for p in [80, 1023, 65536] {
        assert!(st.host_start_sharing("x", p).await.unwrap_err().contains("port"), "{p}");
    }
    assert!(st.host_start_sharing("../x", 25565).await.unwrap_err().contains("invalide"));
    assert!(st.host_start_sharing("inconnue", 25565).await.is_err());
    assert!(st.host_start_sharing("inconnue", 0).await.is_err());
}

#[test]
fn parse_port_lignes_reelles() {
    let l = "[12:00:01] [Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 54321";
    assert_eq!(parse_world_port(l), Some(54321));
    assert_eq!(parse_world_port("[12:00:01] [Server thread/INFO] (Minecraft) Started serving on 54321"), Some(54321));
    assert_eq!(parse_world_port("[Cubelink] LAN: Published LAN server on port 54321"), Some(54321));
    assert_eq!(
        parse_world_port(
            "[12:00:01] [Render thread/INFO]: [STDOUT]: [Cubelink] LAN: Published LAN server on port 54321"
        ),
        Some(54321)
    );
    assert_eq!(
            parse_world_port("[12:00:01] [Client thread/INFO] [STDOUT]: [app.cubelink.agent.LanAgent:log:150]: [Cubelink] LAN: Published LAN server on port 54321"),
            Some(54321)
        );
    assert_eq!(parse_world_port("[12:00:01.123] [Server thread/INFO]: Started serving on 54321"), Some(54321));
    assert_eq!(parse_world_port("Local game hosted on port  1024"), Some(1024));
    assert_eq!(parse_world_port("Started serving on 54321\r"), Some(54321));
    assert_eq!(parse_world_port("[Server thread/INFO]: Started serving on 127.0.0.1:41234"), Some(41234));
    assert_eq!(parse_world_port("[21:24:17] [Server thread/INFO]: Published LAN server on port 60707"), Some(60707));
    assert_eq!(parse_world_port("Published LAN server on port 80"), None);
    assert_eq!(parse_world_port("Started serving on localhost:25565"), Some(25565));
}

#[test]
fn parse_port_faux_positifs() {
    for l in [
        "",
        "[Server thread/INFO]: Starting minecraft server version 1.21.1",
        "Started serving on 80",
        "Started serving on 123456",
        "Started serving on 99999",
        "Started serving on abc",
        "Started serving on 127.0.0.1:80",
        "Started serving on 127.0.0.1:",
        "Local game hosted on port",
        "Done (3.2s)! For help, type \"help\" 54321",
        "Connection to port 54321 refused",
    ] {
        assert_eq!(parse_world_port(l), None, "{l:?}");
    }
}

#[test]
fn arret_du_serveur_integre() {
    assert!(is_server_stop("[12:00:01] [Server thread/INFO] [minecraft/MinecraftServer]: Stopping server"));
    assert!(is_server_stop("[12:00:01] [Server thread/INFO] (Minecraft) Stopping server"));
    assert!(!is_server_stop("[12:00:01] [Server thread/INFO]: <Bob> Stopping server"));
    assert!(!is_server_stop("[12:00:01] [Render thread/INFO]: [CHAT] <Bob> Stopping server"));
}

/// S2 : une ligne de chat (ou de `/say`) ne fournit jamais le port du tunnel, quel que soit le format du journal.
#[test]
fn parse_port_ignore_le_chat() {
    for l in [
        "[12:00:01] [Render thread/INFO] [minecraft/ChatComponent]: [CHAT] Local game hosted on port 25565",
        "[12:00:01] [Render thread/INFO]: [CHAT] <Bob> Local game hosted on port 5432",
        "[12:00:01] [Server thread/INFO] [minecraft/MinecraftServer]: <Bob> Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: <Bob> Local game hosted on port 5432",
        "[12:00:01] [Server thread/INFO] (Minecraft) <Bob> Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: [Not Secure] <Bob> Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: [Bob] Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: [1234] Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: [12:34] Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: <Bob> [STDOUT]: [Cubelink] LAN: Published LAN server on port 5432",
        "[12:00:01] [Server thread/INFO]: <Bob> ]: Started serving on 5432",
        "[12:00:01] [Server thread/INFO]: <Bob> [Cubelink] LAN: Published LAN server on port 5432",
        "[12:00:01] [Server thread/INFO]: * Bob Started serving on 5432",
        "<Bob> Started serving on 5432",
        "[CHAT] Local game hosted on port 5432",
    ] {
        assert_eq!(parse_world_port(l), None, "{l:?}");
    }
}

#[derive(Default)]
struct Rec(Mutex<Vec<String>>);
impl Rec {
    fn log(&self, s: String) {
        self.0.lock().unwrap().push(s);
    }
}
impl P2pBackend for Rec {
    fn presence(&self, _k: &str) -> Presence {
        Presence::Offline
    }
    fn send_request(&self, _t: FriendCodePayload, _n: String) -> BoxFuture<'_, Result<VerifyCode, String>> {
        Box::pin(async { Err("x".into()) })
    }
    fn fetch_manifest(&self, _k: String) -> BoxFuture<'_, Result<crate::p2p_backend::HostManifest, String>> {
        Box::pin(async { Err("x".into()) })
    }
    fn host_start_sharing(&self, id: String, port: u16) -> BoxFuture<'_, Result<(), String>> {
        self.log(format!("share {id} {port}"));
        Box::pin(async { Ok(()) })
    }
    fn host_set_world_port(&self, port: u16) {
        self.log(format!("port {port}"));
    }
    fn host_stop_sharing(&self) {
        self.log("stop".into());
    }
    fn host_cancel_join_requests(&self) {
        self.log("cancel_requests".into());
    }
    fn receive_files(
        &self,
        _k: String,
        _i: String,
        _p: Plan,
        _pr: ProgressFn,
        _c: Arc<TransferControl>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cycle_running_partage_port_detecte_arret() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    let inst = st
        .instances
        .create("Hote", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();

    let mut auto = HostAuto::start(&st, &inst.id);
    auto.on_line("[main/INFO]: Setting user: Steve");
    auto.on_line("[Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 54321");
    auto.on_line("[Render thread/INFO]: [CHAT] Local game hosted on port 54321"); // doublon ignoré
                                                                                  // S2 : le port est définitif une fois le monde ouvert, même face à une ligne valide plus tardive.
    auto.on_line("[Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 5432");
    auto.on_line("[Server thread/INFO]: <Bob> Stopping server"); // chat : le port reste
    auto.on_line("[Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 5433");
    let want = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54321) });
    for _ in 0..100 {
        if st.host_state() == want {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(st.host_state(), want);
    auto.finish().await;
    assert_eq!(st.host_state(), None);

    let log = rec.0.lock().unwrap().clone();
    // Le partage (tâche de fond) et la détection du port peuvent s'entrelacer ; l'arrêt est toujours en dernier.
    assert_eq!(log.len(), 3, "{log:?}");
    assert!(log.contains(&format!("share {} 0", inst.id)), "{log:?}");
    assert!(log.contains(&"port 54321".to_string()), "{log:?}");
    assert_eq!(log[2], "stop");
    let ev: Vec<_> =
        events.lock().unwrap().iter().filter(|(n, _)| n == "host://state").map(|(_, v)| v.clone()).collect();
    let id = &inst.id;
    // Prêt (sans port) et port détecté peuvent s'entrelacer : le dernier avant l'arrêt porte le port, l'arrêt clôt.
    assert!(!ev.is_empty(), "{ev:?}");
    assert_eq!(ev.last().unwrap(), &serde_json::json!({"instance_id": id, "sharing": false, "world_port": null}));
    assert!(ev.contains(&serde_json::json!({"instance_id": id, "sharing": true, "world_port": 54321})), "{ev:?}");
}

/// Attend (au plus 2 s) que `cond` soit vraie.
async fn wait_until(cond: impl Fn() -> bool) {
    for _ in 0..100 {
        if cond() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn monde_quitte_remet_port_a_zero_puis_reouvre() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    let inst = st
        .instances
        .create("Hote", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();
    let id = inst.id.clone();
    let state = |port: Option<u16>| Some(HostState { instance_id: id.clone(), sharing: true, world_port: port });
    let ports =
        |rec: &Rec| rec.0.lock().unwrap().iter().filter(|l| l.starts_with("port ")).cloned().collect::<Vec<_>>();
    let state_events = |events: &std::sync::Mutex<Vec<(String, serde_json::Value)>>| {
        events.lock().unwrap().iter().filter(|(n, _)| n == "host://state").map(|(_, v)| v.clone()).collect::<Vec<_>>()
    };

    let mut auto = HostAuto::start(&st, &id);
    wait_until(|| st.host_state().is_some()).await; // partage prêt, sans port
    auto.on_line("[Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 54321");
    assert_eq!(st.host_state(), state(Some(54321)));

    // Un « Stopping server » du chat ne ferme rien.
    auto.on_line("[Server thread/INFO]: <Bob> Stopping server");
    assert_eq!(st.host_state(), state(Some(54321)));

    // Monde quitté : plus de port côté tunnel, état et événement à jour, partage des fichiers conservé.
    auto.on_line("[Server thread/INFO] [minecraft/MinecraftServer]: Stopping server");
    assert_eq!(st.host_state(), state(None));
    assert_eq!(ports(&rec), ["port 54321", "port 0"]);
    let last = state_events(&events).last().cloned().unwrap();
    assert_eq!(last, serde_json::json!({"instance_id": id, "sharing": true, "world_port": null}));

    // Un deuxième arrêt (ou une ligne en double) ne change rien : ni événement ni appel au backend.
    let n_events = state_events(&events).len();
    auto.on_line("[Server thread/INFO] [minecraft/MinecraftServer]: Stopping server");
    assert_eq!(state_events(&events).len(), n_events);
    assert_eq!(ports(&rec), ["port 54321", "port 0"]);

    // Réouverture sur un autre port.
    auto.on_line("[Server thread/INFO] [minecraft/IntegratedServer]: Started serving on 54999");
    assert_eq!(st.host_state(), state(Some(54999)));
    assert_eq!(ports(&rec), ["port 54321", "port 0", "port 54999"]);
    let last = state_events(&events).last().cloned().unwrap();
    assert_eq!(last, serde_json::json!({"instance_id": id, "sharing": true, "world_port": 54999}));

    auto.finish().await;
    assert_eq!(st.host_state(), None);
}

#[tokio::test]
async fn monde_quitte_revoque_invitations_et_acces_sauf_groupe() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let rec = Arc::new(Rec::default());
    st.set_backend(rec.clone());
    let inst = st
        .instances
        .create("Hote", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048)
        .unwrap();
    let open =
        || *lock(&st.host) = Some(HostState { instance_id: inst.id.clone(), sharing: true, world_port: Some(54321) });

    // Un invité (accès solo) perd l'accès avec le monde, et les demandes à rejoindre en attente sont annulées côté backend.
    open();
    st.access.allow_friend(&[1; 32], crate::guest_pass::PassOrigin::Invite);
    st.host_world_closed(&inst.id);
    assert!(!st.access.contains(&[1; 32]));
    assert!(rec.0.lock().unwrap().contains(&"cancel_requests".to_string()), "demandes en attente annulées");
    rec.0.lock().unwrap().clear();

    // Serveur de groupe servi : le tunnel et l'accès des membres ne sont pas touchés.
    open();
    st.access.allow_members(p2p_lib::hearth::model::GroupId([7u8; 16]), [[2u8; 32]]);
    st.host_world_closed(&inst.id);
    assert!(st.access.contains(&[2; 32]), "accès du groupe conservé");
    assert!(rec.0.lock().unwrap().is_empty(), "le tunnel du groupe n'est pas touché");

    // Une autre instance ne ferme pas ce monde.
    open();
    st.host_world_closed("autre");
    assert_eq!(st.host_state().unwrap().world_port, Some(54321));
}
