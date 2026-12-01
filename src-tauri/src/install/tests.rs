#[cfg(unix)]
use std::path::Path;
use std::sync::atomic::Ordering;

use super::download::fetch_bytes;
#[cfg(unix)]
use super::java::resolve_setting;
use super::*;

/// Une connexion qui accepte puis ne répond plus doit échouer en `Network` (le lancement ne reste pas figé).
/// Délai court injecté ; le client de production utilise `core_lib::http::builder()` (30 s).
#[tokio::test]
async fn telechargement_bloque_echoue_en_network() {
    use std::time::{Duration, Instant};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/lib.jar", l.local_addr().unwrap());
    let srv = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            held.push(s);
        }
    });
    let client = core_lib::http::builder_with(Duration::from_secs(5), Duration::from_millis(300)).build().unwrap();
    let t = Instant::now();
    let err = fetch_bytes(&client, &url).await.unwrap_err();
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert!(matches!(&err, Error::Network(m) if m.contains("délai dépassé")), "{err:?}");
    srv.abort();
}

/// Une requête qui ne répond jamais s'interrompt dès que le drapeau est levé (et pas au bout du délai réseau).
#[tokio::test]
async fn annulation_interrompt_une_requete_bloquee() {
    use std::time::{Duration, Instant};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/lib.jar", l.local_addr().unwrap());
    let srv = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = l.accept().await {
            held.push(s);
        }
    });
    let client = core_lib::http::builder_with(Duration::from_secs(30), Duration::from_secs(30)).build().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        c2.store(true, Ordering::SeqCst);
    });
    let t = Instant::now();
    let err = cancellable(&cancel, fetch_bytes(&client, &url)).await.unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err:?}");
    assert!(t.elapsed() >= Duration::from_millis(200) && t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    srv.abort();
}

#[tokio::test]
async fn drapeau_deja_leve_rien_n_est_lance() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let cancel = Arc::new(AtomicBool::new(true));
    // `cancellable` refuse de démarrer
    let r: Result<()> = cancellable(&cancel, async { panic!("ne doit pas être lancé") }).await;
    assert!(matches!(r, Err(Error::Cancelled)));
    // `ensure_game_with` rend `Cancelled` avant tout accès réseau ou disque
    let store = core_lib::instance::InstanceStore::new(paths.instances.clone());
    let inst =
        store.create("T", "1.21.1", LoaderSpec { loader: Loader::Vanilla, version: String::new() }, 2048).unwrap();
    let progress: Progress = Arc::new(|m| panic!("aucune étape ne doit démarrer : {m}"));
    let err = ensure_game_with(&paths, &inst, None, progress, cancel).await.unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err:?}");
    assert!(!paths.versions.join("1.21.1").exists());
}

// --- Java réglé à la main (#71) : un faux `java` (script shell) exécuté pour de vrai ---------------------------

/// Écrit un exécutable qui imprime `output` sur stderr, comme `java -version`.
#[cfg(unix)]
fn fake_java(dir: &Path, name: &str, output: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\ncat >&2 <<'EOF'\n{output}\nEOF\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[cfg(unix)]
fn says(major: &str) -> String {
    format!("openjdk version \"{major}\" 2024-01-16\nOpenJDK Runtime Environment Temurin")
}

#[test]
fn reglage_d_instance_prioritaire_sur_le_global() {
    let g = || Some("/g/java".to_string());
    assert_eq!(JavaSetting::for_instance(Some("/i/java"), g()), Some(JavaSetting::Instance("/i/java".into())));
    assert_eq!(JavaSetting::for_instance(Some("  "), g()), Some(JavaSetting::Global("/g/java".into())));
    assert_eq!(JavaSetting::for_instance(None, g()), Some(JavaSetting::Global("/g/java".into())));
    assert_eq!(JavaSetting::for_instance(None, Some(" ".into())), None);
    assert_eq!(JavaSetting::global(None), None);
}

#[cfg(unix)]
#[tokio::test]
async fn java_global_qui_ne_convient_pas_est_ignore_celui_de_l_instance_echoue() {
    let dir = tempfile::tempdir().unwrap();
    let j17 = fake_java(dir.path(), "j17", &says("17.0.9")).display().to_string();
    // Global 17 pour Minecraft 1.21.1 (Java 21) : ignoré, on retombe sur la sélection automatique.
    assert_eq!(resolve_setting(&JavaSetting::Global(j17.clone()), 21, "1.21.1").await.unwrap(), None);
    // Instance : échec explicite, avec les deux versions et la version de Minecraft.
    let err = resolve_setting(&JavaSetting::Instance(j17.clone()), 21, "1.21.1").await.unwrap_err();
    let msg = err.to_string();
    assert!(matches!(err, Error::Invalid(_)), "{err:?}");
    assert!(msg.contains("Java 17") && msg.contains("Java 21") && msg.contains("1.21.1"), "{msg}");
    // Un Java qui convient est gardé, dans les deux cas ; un Java 17 convient à un Minecraft 1.18 (Java 17).
    assert_eq!(
        resolve_setting(&JavaSetting::Global(j17.clone()), 17, "1.18.2").await.unwrap(),
        Some(PathBuf::from(&j17))
    );
    assert_eq!(
        resolve_setting(&JavaSetting::Instance(j17.clone()), 17, "1.18.2").await.unwrap(),
        Some(PathBuf::from(&j17))
    );
    // Java 21 global pour un 1.12.2 (Java 8) : refusé.
    let j21 = fake_java(dir.path(), "j21", &says("21.0.2")).display().to_string();
    assert_eq!(resolve_setting(&JavaSetting::Global(j21.clone()), 8, "1.12.2").await.unwrap(), None);
    // Java d'instance plus récent pour un vieux Minecraft : choix explicite, gardé ; plus ancien que requis : échec.
    assert_eq!(
        resolve_setting(&JavaSetting::Instance(j17.clone()), 8, "1.16.5").await.unwrap(),
        Some(PathBuf::from(&j17))
    );
    let j8 = fake_java(dir.path(), "j8", &says("1.8.0_392")).display().to_string();
    assert!(matches!(resolve_setting(&JavaSetting::Instance(j8), 17, "1.18.2").await, Err(Error::Invalid(_))));
}

#[cfg(unix)]
#[tokio::test]
async fn java_illisible_ou_introuvable() {
    let dir = tempfile::tempdir().unwrap();
    // Sortie inhabituelle : on ne peut pas juger, le réglage est gardé tel quel (comportement d'avant).
    let odd = fake_java(dir.path(), "odd", "version inconnue").display().to_string();
    assert_eq!(
        resolve_setting(&JavaSetting::Global(odd.clone()), 21, "1.21.1").await.unwrap(),
        Some(PathBuf::from(&odd))
    );
    // Introuvable : le global est ignoré, celui de l'instance fait échouer.
    let gone = dir.path().join("absent").display().to_string();
    assert_eq!(resolve_setting(&JavaSetting::Global(gone.clone()), 21, "1.21.1").await.unwrap(), None);
    assert!(matches!(resolve_setting(&JavaSetting::Instance(gone), 21, "1.21.1").await, Err(Error::NotFound(_))));
}

/// De bout en bout dans `resolve_java` : un Java 17 global pour un Minecraft qui veut Java 21 n'est pas utilisé,
/// c'est le Java 21 présent dans le dossier de runtimes de Cubelink qui est retenu (aucun téléchargement).
#[cfg(unix)]
#[tokio::test]
async fn resolve_java_prefere_le_java_installe_au_global_inadapte() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let jre21 = paths.java.join("temurin-21");
    std::fs::create_dir_all(jre21.join("bin")).unwrap();
    let exe = fake_java(&jre21.join("bin"), "java", &says("21.0.2"));
    std::fs::write(jre21.join("release"), "JAVA_VERSION=\"21.0.2\"\nIMPLEMENTOR=\"Eclipse Adoptium\"\n").unwrap();
    let j17 = fake_java(dir.path(), "j17", &says("17.0.9")).display().to_string();
    let cancel = Arc::new(AtomicBool::new(false));

    let got = resolve_java(&paths, 21, "1.21.1", Some(&JavaSetting::Global(j17.clone())), &cancel).await.unwrap();
    assert_eq!(got, exe);
    // Le même Java 17, propre à l'instance : le lancement échoue au lieu de planter dans la JVM.
    let err = resolve_java(&paths, 21, "1.21.1", Some(&JavaSetting::Instance(j17.clone())), &cancel).await.unwrap_err();
    assert!(err.to_string().contains("Java 17"), "{err}");
    // Et pour une version de Minecraft qui accepte Java 17, le global est bien utilisé.
    let got = resolve_java(&paths, 17, "1.18.2", Some(&JavaSetting::Global(j17.clone())), &cancel).await.unwrap();
    assert_eq!(got, PathBuf::from(j17));
}

#[test]
fn chemins_et_versions() {
    assert!(safe_rel("org/lwjgl/a.jar").is_ok());
    for bad in ["", "../x", "/x", "a\\b", "C:/x", "a//b"] {
        assert!(safe_rel(bad).is_err(), "{bad}");
    }
    assert!(safe_version("1.21.1") && safe_version("21.1.77-beta"));
    assert!(!safe_version("../1") && !safe_version("") && !safe_version("a b"));
}

/// Mesure (manuelle) : durée de `ensure_game` sur une instance déjà installée du vrai dossier de données.
///   CUBELINK_TIMING_DIR=<dossier de données> CUBELINK_TIMING_ID=<instance> cargo test -p cubelink --lib mesure_ensure_game -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn mesure_ensure_game() {
    let (Ok(dir), Ok(id)) = (std::env::var("CUBELINK_TIMING_DIR"), std::env::var("CUBELINK_TIMING_ID")) else {
        return;
    };
    let paths = Paths::new(std::path::Path::new(&dir));
    let inst = core_lib::instance::InstanceStore::new(paths.instances.clone()).get(&id).unwrap();
    for run in 1..=2 {
        let t = std::time::Instant::now();
        let last = std::sync::Arc::new(std::sync::Mutex::new(t));
        let l2 = last.clone();
        let progress: Progress = std::sync::Arc::new(move |m: String| {
            let mut g = l2.lock().unwrap();
            eprintln!("  [{:>6} ms] {m}", g.elapsed().as_millis());
            *g = std::time::Instant::now();
        });
        ensure_game(&paths, &inst, None, progress).await.unwrap();
        eprintln!(
            "run {run} : total {} ms (dernier palier : {} ms)",
            t.elapsed().as_millis(),
            last.lock().unwrap().elapsed().as_millis()
        );
    }
}
