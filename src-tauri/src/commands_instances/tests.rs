use super::launcher_import::LauncherImportGuard;
use super::*;
use crate::state::lock;
use crate::state::test_support::test_state;
use core_lib::launch_run::{LaunchEvent, LaunchPhase};
use core_lib::types::{Loader, LoaderSpec, PackOrigin, Profile};

#[test]
fn un_import_d_instance_ne_demarre_pas_deux_fois_sur_le_meme_dossier() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    let g = LauncherImportGuard::begin(&a).expect("premier import");
    assert!(LauncherImportGuard::begin(&a).is_none(), "même dossier : refusé");
    assert!(LauncherImportGuard::begin(&b).is_some(), "autre dossier : accepté");
    drop(g);
    assert!(LauncherImportGuard::begin(&a).is_some(), "libéré à la fin");
}

#[tokio::test]
async fn import_d_un_autre_lanceur_valide_ses_entrees_avant_de_toucher_au_disque() {
    let d = tempfile::tempdir().unwrap();
    let (st, _) = test_state(d.path());
    let nothing = d.path().join("rien");
    assert!(st.launcher_import_scan(Some(nothing.display().to_string())).await.is_err());
    let e = st.launcher_import_run(&nothing.display().to_string(), Launcher::Prism, None, None).await.unwrap_err();
    assert!(e.contains("introuvable"), "{e}");
    let e = st.launcher_import_run(&d.path().display().to_string(), Launcher::Prism, None, Some(12)).await.unwrap_err();
    assert!(e.contains("mémoire"), "{e}");
    // Un dossier qui n'est pas une instance de ce lanceur : refusé, aucune instance créée.
    let e =
        st.launcher_import_run(&d.path().display().to_string(), Launcher::Curseforge, None, None).await.unwrap_err();
    assert!(e.contains("instance"), "{e}");
    assert!(st.instances_list().is_empty());
}

#[tokio::test]
async fn attach_pack_origin_known_hash_unknown_and_explicit() {
    use core_lib::browse::Providers;
    use core_lib::providers::curseforge_api::CfApi;
    use core_lib::providers::modrinth_api::ModrinthClient;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let d = tempfile::tempdir().unwrap();
    let (state, _ev) = test_state(d.path());
    let mr = MockServer::start().await;
    let cf = MockServer::start().await;
    let p = Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback: true,
    };
    let spec = LoaderSpec { loader: Loader::Fabric, version: "0.1".into() };
    let file = d.path().join("pack.mrpack");
    std::fs::write(&file, b"un mrpack").unwrap();
    let sha1 = core_lib::unknown_mods::sha1_hex(b"un mrpack");
    Mock::given(method("GET"))
        .and(path(format!("/v2/version_file/{sha1}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "VER1", "project_id": "PROJ1", "version_number": "1.2", "files": [], "dependencies": []})))
        .mount(&mr)
        .await;
    // 1. .mrpack local reconnu par son empreinte : origine écrite dans l'instance et dans instance.json.
    let a = state.instances.create("A", "1.21.1", spec.clone(), 2048).unwrap();
    let a = state.attach_pack_origin(&p, a, None, Some(file.clone())).await;
    let want = PackOrigin { source: "modrinth".into(), project_id: "PROJ1".into(), version_id: "VER1".into() };
    assert_eq!(a.pack, Some(want.clone()));
    let raw = std::fs::read_to_string(d.path().join("instances").join(&a.id).join("instance.json")).unwrap();
    assert!(raw.contains("PROJ1") && raw.contains("VER1"), "{raw}");
    assert_eq!(state.instances.get(&a.id).unwrap().pack, Some(want));
    // 2. Hash inconnu (404 par défaut du faux serveur) : pas d'origine, pas d'erreur.
    std::fs::write(&file, b"pack modifie").unwrap();
    let b = state.instances.create("B", "1.21.1", spec.clone(), 2048).unwrap();
    let b = state.attach_pack_origin(&p, b, None, Some(file.clone())).await;
    assert_eq!(b.pack, None);
    assert_eq!(state.instances.get(&b.id).unwrap().pack, None);
    // 3. Origine fournie (Parcourir) : posée telle quelle, sans interroger Modrinth (aucune cible de hash).
    let c = state.instances.create("C", "1.21.1", spec, 2048).unwrap();
    let given = PackOrigin { source: "curseforge".into(), project_id: "50".into(), version_id: "7".into() };
    // Relevé écrit à l'import, sans origine : l'origine posée le date, il devient utilisable pour la mise à jour.
    let g = state.instances.game_dir(&c.id).unwrap();
    std::fs::write(g.join(core_lib::modpack_update::RECORD_FILE), br#"{"format":1,"origin":null,"files":{}}"#).unwrap();
    assert!(core_lib::modpack_update::needs_old_pack(&state.instances, &c.id).unwrap());
    let c = state.attach_pack_origin(&p, c, Some(given.clone()), None).await;
    assert_eq!(c.pack, Some(given));
    assert!(!core_lib::modpack_update::needs_old_pack(&state.instances, &c.id).unwrap());
}

fn vanilla() -> LoaderSpec {
    LoaderSpec { loader: Loader::Vanilla, version: String::new() }
}

/// Réel (disque, vraie RAM de la machine, vrai java) : la mémoire « Automatique » suit le nombre de jars de `mods/`,
/// l'instance et le réglage manuel l'emportent, et la JVM accepte vraiment le `-Xmx` calculé.
#[test]
fn memoire_automatique_au_lancement() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.settings_get().default_ram_mb, 0, "Automatique par défaut");
    let phys = core_lib::sysmem::physical_ram_mb();
    let mut inst = st.instances.create("Auto", "1.21.1", vanilla(), core_lib::instance::RAM_DEFAULT).unwrap();
    assert_eq!(st.launch_ram_mb(&inst), core_lib::instance::auto_ram_mb(0, phys));
    let mods = st.instances.game_dir(&inst.id).unwrap().join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    for n in 0..120 {
        std::fs::write(mods.join(format!("m{n}.jar")), b"x").unwrap();
    }
    // `inst` est l'ancienne copie (0 mod) : le lancement recompte sur le disque.
    let auto = st.launch_ram_mb(&inst);
    assert_eq!(auto, core_lib::instance::auto_ram_mb(120, phys));
    assert!(auto >= core_lib::instance::auto_ram_mb(0, phys) && auto.is_multiple_of(256) && auto >= 1024, "{auto}");
    if phys.is_some_and(|p| p >= 10 * 1024) {
        assert_eq!(auto, 6144, "120 mods sur un PC de 10 Go ou plus");
    }
    // Réglage global manuel, puis réglage de l'instance.
    lock(&st.settings).default_ram_mb = 3072;
    assert_eq!(st.launch_ram_mb(&inst), 3072);
    inst.ram_mb = 2048;
    assert_eq!(st.launch_ram_mb(&inst), 2048);

    // Vrai java : le tas maximal obtenu est bien celui demandé.
    let Ok(out) = std::process::Command::new("java")
        .args([format!("-Xmx{auto}M"), "-XX:+PrintFlagsFinal".into(), "-version".into()])
        .output()
    else {
        return; // pas de java sur cette machine
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let heap: u64 = text
        .lines()
        .find(|l| l.contains(" MaxHeapSize "))
        .and_then(|l| l.split('=').nth(1))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("MaxHeapSize introuvable : {text}"));
    let want = u64::from(auto) * 1024 * 1024;
    assert!(heap.abs_diff(want) <= want / 50, "java a pris {heap} octets au lieu de {want}");
}

/// Réel (disque, sockets, tâche de lancement) : le jeu à télécharger ne répond jamais ; « Annuler le lancement »
/// interrompt la préparation tout de suite, émet `exited` (jamais `failed`), libère l'instance, qui se relance aussitôt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn annuler_pendant_la_preparation_libere_l_instance() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    // Serveur muet : la connexion TLS vers le jar du jeu reste en attente.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            held.push(s);
        }
    });
    let inst = st.instances.create("Lent", "1.21.1", vanilla(), 2048).unwrap();
    let vdir = st.paths.versions.join("1.21.1");
    std::fs::create_dir_all(&vdir).unwrap();
    std::fs::write(
        vdir.join("1.21.1.json"),
        serde_json::json!({
            "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main",
            "assetIndex": { "id": "17", "url": format!("https://127.0.0.1:{port}/i.json"), "sha1": "0".repeat(40), "size": 1 },
            "downloads": { "client": { "url": format!("https://127.0.0.1:{port}/c.jar"), "sha1": "0".repeat(40), "size": 10 } },
            "javaVersion": { "majorVersion": 21 }
        })
        .to_string(),
    )
    .unwrap();
    // Java imposé par le réglage : la recherche de Java ne touche pas au réseau.
    std::fs::create_dir_all(dir.path().join("faux-java")).unwrap();
    let java = dir.path().join("faux-java").join("java");
    std::fs::write(&java, b"#!/bin/sh\n").unwrap();
    lock(&st.settings).java_path = Some(java.display().to_string());
    *lock(&st.profile) =
        Some(Profile::Offline { name: "Test".into(), uuid: "00000000-0000-0000-0000-000000000000".into() });

    let states = |events: &crate::state::test_support::Events| -> Vec<(String, Option<String>)> {
        lock(events)
            .iter()
            .filter(|(n, _)| n == "launch://state")
            .map(|(_, v)| (v["state"].as_str().unwrap().to_string(), v["message"].as_str().map(str::to_string)))
            .collect()
    };
    for tour in 1..=2 {
        let before = states(&events).len();
        st.launch_with(&inst.id, None).await.unwrap_or_else(|e| panic!("tour {tour} : {e}"));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(lock(&st.game).as_deref(), Some(inst.id.as_str()), "préparation en cours");
        let t = Instant::now();
        st.instances_kill(&inst.id).await.unwrap();
        loop {
            if states(&events)[before..].iter().any(|(s, _)| s == "exited") {
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(3), "pas d'exited : {:?}", states(&events));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let seq = states(&events)[before..].to_vec();
        assert!(seq.iter().all(|(s, _)| s != "failed"), "{seq:?}");
        assert_eq!(seq.last().unwrap(), &("exited".to_string(), None), "{seq:?}");
        assert!(seq.iter().any(|(s, m)| s == "preparing" && m.as_deref() == Some("Annulation en cours…")), "{seq:?}");
        // `exited` part après la libération : un nouveau clic sur « Jouer » passe tout de suite.
        assert!(lock(&st.game).is_none() && lock(&st.launch_cancel).is_none() && lock(&st.game_handle).is_none());
    }
    srv.abort();
}

#[tokio::test]
async fn creation_invalide_donne_une_erreur_claire() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let e = st.instances_create("  ".into(), "1.21.1".into(), vanilla(), 4096).await.unwrap_err();
    assert!(e.contains("nom"), "{e}");
    let e = st.instances_create("Mon monde".into(), "../x".into(), vanilla(), 4096).await.unwrap_err();
    assert!(e.contains("Minecraft"), "{e}");
    let e = st.instances_create("Mon monde".into(), "1.21.1".into(), vanilla(), 10).await.unwrap_err();
    assert!(e.contains("mémoire"), "{e}");
    let bad = LoaderSpec { loader: Loader::Fabric, version: "a b".into() };
    assert!(st.instances_create("Mon monde".into(), "1.21.1".into(), bad, 4096).await.is_err());
    assert!(st.instances_list().is_empty(), "aucune instance ne doit rester");
}

#[test]
fn mrpack_valide_extension_et_existence() {
    let dir = tempfile::tempdir().unwrap();
    let txt = dir.path().join("a.txt");
    std::fs::write(&txt, b"x").unwrap();
    assert!(validate_mrpack_path(txt.to_str().unwrap()).unwrap_err().contains(".mrpack"));
    assert!(validate_mrpack_path(dir.path().join("absent.mrpack").to_str().unwrap())
        .unwrap_err()
        .contains("introuvable"));
    let ok = dir.path().join("p.MRPACK");
    std::fs::write(&ok, b"x").unwrap();
    assert!(validate_mrpack_path(ok.to_str().unwrap()).is_ok());
}

#[test]
fn evenements_de_lancement() {
    assert_eq!(state_for("a", &LaunchEvent::Started { pid: 1 }).unwrap().state, LaunchPhase::Running);
    assert!(state_for("a", &LaunchEvent::Output("x".into())).is_none());
    let f = state_for("a", &LaunchEvent::Failed { message: "échec dans C:\\Users\\bob\\x".into() }).unwrap();
    assert_eq!(f.state, LaunchPhase::Failed);
    assert!(!f.message.unwrap().contains("bob"));
}

#[tokio::test]
async fn lancement_refuse_sans_profil_ou_id_invalide() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert!(st.instances_launch("../x").await.is_err());
    assert!(st.instances_launch("inconnue").await.is_err());
    let inst = st.instances.create("Test", "1.21.1", vanilla(), 2048).unwrap();
    assert!(st.instances_launch(&inst.id).await.unwrap_err().contains("connectez-vous"));
}

/// Changement de modpack dont le lancement suivant est REFUSE (chaque refus de `launch_with`) : le rideau, reste ferme a
/// mi-barre apres la fin de l'ancien jeu, se rouvre sur le launcher, et l'erreur revient a l'interface.
#[tokio::test(flavor = "multi_thread")]
async fn changement_de_modpack_lancement_refuse_rouvre_le_rideau() {
    use crate::stage::fake::{switch_pending, FakeHost};
    use cubelink_host::flow::Flow;
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let fake = FakeHost::new();
    fake.install(&st.stage);
    let inst = st.instances.create("Neuf", "0.0-inexistante", vanilla(), 2048).unwrap();
    let check = |what: &str, r: Result<(), String>| {
        assert!(r.is_err(), "{what} : refus attendu");
        assert!(!fake.curtain_stuck(), "{what} : rideau reste ferme ({:?})", fake.flow());
        assert_eq!(fake.flow(), Flow::Launcher, "{what}");
    };
    switch_pending(&st.stage, &fake);
    check("identifiant invalide", st.launch_with("../x", None).await);
    switch_pending(&st.stage, &fake);
    check("instance inconnue", st.launch_with("inconnue", None).await);
    switch_pending(&st.stage, &fake);
    check("pas de compte (jeton refuse)", st.launch_with(&inst.id, None).await);
    *lock(&st.profile) = Some(Profile::Offline { name: "Steve".into(), uuid: "0".repeat(32) });
    switch_pending(&st.stage, &fake);
    *lock(&st.game) = Some("autre".into());
    check("verrou de jeu deja pris", st.launch_with(&inst.id, None).await);
    *lock(&st.game) = None;
    switch_pending(&st.stage, &fake);
    st.quit.begin_quit();
    let r = st.launch_with(&inst.id, None).await;
    assert!(r.as_ref().is_err_and(|e| e.contains("en train de se fermer")), "{r:?}");
    check("launcher en cours de fermeture", r);
    assert!(lock(&st.game).is_none(), "aucun lancement engage pendant la fermeture");
}

/// Lancement ACCEPTE apres un changement de modpack, mais qui echoue pendant la preparation (version introuvable) : la
/// tache de jeu s'arrete avant `watch`, le rideau se rouvre sur le launcher et l'echec est annonce a l'interface.
#[tokio::test(flavor = "multi_thread")]
async fn changement_de_modpack_echec_de_preparation_rouvre_le_rideau() {
    use crate::stage::fake::{switch_pending, FakeHost};
    use cubelink_host::flow::Flow;
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    let fake = FakeHost::new();
    fake.install(&st.stage);
    let inst = st.instances.create("Neuf", "0.0-inexistante", vanilla(), 2048).unwrap();
    *lock(&st.profile) = Some(Profile::Offline { name: "Steve".into(), uuid: "0".repeat(32) });
    switch_pending(&st.stage, &fake);
    st.launch_with(&inst.id, None).await.unwrap();
    assert_eq!(fake.count("begin"), 2, "le lancement est entre dans la zone integree");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while lock(&st.game).is_some() {
        assert!(std::time::Instant::now() < deadline, "la tache de jeu ne s'arrete pas");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(!fake.curtain_stuck(), "{:?}", fake.flow());
    assert_eq!(fake.flow(), Flow::Launcher);
    assert_eq!(fake.count("watch"), 1, "le nouveau jeu n'a jamais demarre");
    let failed = lock(&events).iter().any(|(n, v)| {
        n == "launch://state" && v["id"] == inst.id.as_str() && v["state"] == "failed" && v["message"].is_string()
    });
    assert!(failed, "l'echec reste visible du joueur : {:?}", lock(&events));
}

/// Le jeu suivant s'ouvre HORS de la zone integree (reglage coupe entre la fermeture et le lancement) : plus personne ne
/// rouvrirait le rideau du changement de modpack.
#[tokio::test(flavor = "multi_thread")]
async fn changement_de_modpack_vers_un_jeu_hors_scene_rouvre_le_rideau() {
    use crate::stage::fake::{switch_pending, FakeHost};
    use cubelink_host::flow::Flow;
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    let fake = FakeHost::new();
    fake.install(&st.stage);
    let inst = st.instances.create("Neuf", "0.0-inexistante", vanilla(), 2048).unwrap();
    *lock(&st.profile) = Some(Profile::Offline { name: "Steve".into(), uuid: "0".repeat(32) });
    switch_pending(&st.stage, &fake);
    st.stage.set_wanted(false);
    st.launch_with(&inst.id, None).await.unwrap();
    assert_eq!(fake.count("begin"), 1, "ce lancement n'entre pas dans la zone integree");
    assert!(!fake.curtain_stuck(), "{:?}", fake.flow());
    assert_eq!(fake.flow(), Flow::Launcher);
}

/// Régression : le lancement lançait `tokio::spawn` depuis une commande synchrone (« no reactor running »).
/// Ici AUCUN runtime tokio n'est actif sur le thread de test : le chemin qui lance la tâche ne doit pas paniquer.
#[test]
fn lancement_ne_panique_pas_hors_runtime_tokio() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert!(tokio::runtime::Handle::try_current().is_err());
    // Version inexistante : la tâche de fond échoue vite, sans télécharger le jeu.
    let inst = st.instances.create("Test", "0.0-inexistante", vanilla(), 2048).unwrap();
    *lock(&st.profile) = Some(Profile::Offline { name: "Steve".into(), uuid: "0".repeat(32) });
    let (st2, id) = (st.clone(), inst.id.clone());
    // Comme Tauri : le futur de la commande est piloté par le runtime de Tauri.
    let r = tauri::async_runtime::block_on(async move { st2.instances_launch(&id).await });
    assert!(r.is_ok(), "{r:?}");
}
