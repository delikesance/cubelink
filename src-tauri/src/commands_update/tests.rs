use super::failure::{classify, friendly, FailureKind};
use super::package::{package_name, packaged_message, purge_cache, store_package, RELEASE_URL};
use super::state::{after_failure, after_no_update, disabled_phase};

#[test]
fn version_found_is_offered_not_downloaded() {
    let mut s = super::UpdateState::new("0.1.0".into(), super::UpdatePhase::Checking);
    s.downloaded = 7;
    super::state::offer_found(&mut s, "0.2.0".into(), None, 42);
    assert_eq!(s.phase, super::UpdatePhase::Available);
    assert_eq!((s.version.as_deref(), s.downloaded, s.last_checked), (Some("0.2.0"), 0, Some(42)));
}

#[test]
fn download_only_starts_from_an_offered_version() {
    use super::UpdatePhase as P;
    assert!(super::state::may_start_download(P::Available));
    for p in
        [P::Idle, P::Checking, P::UpToDate, P::Downloading, P::Ready, P::AvailableManual, P::Error, P::ManagedByStore]
    {
        assert!(!super::state::may_start_download(p), "{p:?}");
    }
}

/// Régression : une AppImage en cours d'exécution ne s'ouvre pas en écriture (ETXTBSY), mais l'updater la
/// remplace par renommage : elle doit être jugée modifiable.
#[cfg(target_os = "linux")]
#[test]
fn appimage_running_is_still_writable() {
    let Some(sleep) = ["/bin/sleep", "/usr/bin/sleep", "/run/current-system/sw/bin/sleep"]
        .into_iter()
        .find(|p| std::path::Path::new(p).is_file())
    else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("Cubelink.AppImage");
    std::fs::copy(sleep, &exe).unwrap();
    // Un fork d'un autre test peut tenir brièvement le fichier ouvert en écriture (ETXTBSY au lancement) : on réessaie.
    let mut child = (0..20)
        .find_map(|_| {
            std::process::Command::new(&exe)
                .arg("30")
                .spawn()
                .map_err(|_| std::thread::sleep(std::time::Duration::from_millis(50)))
                .ok()
        })
        .expect("lancement du faux binaire");
    let writable = super::package::appimage_writable(exe.to_str().unwrap());
    child.kill().unwrap();
    let _ = child.wait();
    assert!(writable);
}

/// Un dossier en lecture seule empêche le renommage : pas modifiable.
#[cfg(target_os = "linux")]
#[test]
fn appimage_in_readonly_dir_is_not_writable() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // En root, un dossier 0o555 reste modifiable : le test n'a pas de sens.
    if std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("Cubelink.AppImage");
    std::fs::write(&exe, b"x").unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = super::package::appimage_writable(exe.to_str().unwrap());
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!writable);
}

use super::*;

const NIX: &str = "/nix/store/abc-cubelink-0.1.14-extracted/bin/cubelink";

#[test]
fn windows_inchange() {
    assert_eq!(install_kind(false, None, "C:\\Program Files\\Cubelink\\cubelink.exe", true), InstallKind::Standard);
    assert_eq!(install_kind(false, None, "C:\\Program Files\\WindowsApps\\X\\cubelink.exe", true), InstallKind::Store);
}

#[test]
fn appimage_inscriptible() {
    assert_eq!(
        install_kind(true, Some("/home/u/Cubelink.AppImage"), "/tmp/.mount_x/usr/bin/cubelink", true),
        InstallKind::AppImage
    );
}

#[test]
fn appimage_lecture_seule_ou_absente() {
    assert_eq!(
        install_kind(true, Some("/opt/Cubelink.AppImage"), "/tmp/.mount_x/cubelink", false),
        InstallKind::Packaged(Packager::Autre)
    );
    assert_eq!(install_kind(true, None, "/usr/bin/cubelink", true), InstallKind::Packaged(Packager::Autre));
}

#[test]
fn paquet_nix() {
    assert_eq!(install_kind(true, None, NIX, false), InstallKind::Packaged(Packager::Nix));
    assert_eq!(install_kind(true, Some("/nix/store/x.AppImage"), "/tmp/y", true), InstallKind::Packaged(Packager::Nix));
}

#[test]
fn paquet_ecrit_puis_relu_identique() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("pas/encore/la");
    let bytes: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
    let p = store_package(&dir, "0.2.0", &bytes).unwrap();
    assert_eq!(p, dir.join("cubelink-0.2.0.pkg"));
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
    assert!(!dir.join("cubelink-0.2.0.part").exists(), "aucun .part ne doit rester");
}

#[test]
fn nom_de_paquet_sans_separateur() {
    let n = package_name("../1.0/x y", "pkg");
    assert!(!n.contains('/') && !n.contains(' '));
    assert_eq!(package_name("1.2.3-beta.1+b", "part"), "cubelink-1.2.3-beta.1+b.part");
}

#[test]
fn ecriture_impossible_donne_une_erreur() {
    let tmp = tempfile::tempdir().unwrap();
    let fichier = tmp.path().join("fichier");
    std::fs::write(&fichier, b"x").unwrap();
    // Le « dossier » de cache est sous un fichier : création impossible.
    assert!(store_package(&fichier.join("update"), "1.0.0", b"abc").is_err());
}

#[test]
fn purge_ne_touche_que_les_paquets() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    for n in ["cubelink-1.0.0.pkg", "cubelink-1.1.0.pkg", "cubelink-1.1.0.part", "autre.pkg", "cubelink-notes.txt"] {
        std::fs::write(d.join(n), b"x").unwrap();
    }
    purge_cache(d, Some(&d.join("cubelink-1.1.0.pkg")));
    let mut restants: Vec<String> =
        std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    restants.sort();
    assert_eq!(restants, ["autre.pkg", "cubelink-1.1.0.pkg", "cubelink-notes.txt"]);
    purge_cache(d, None);
    assert!(!d.join("cubelink-1.1.0.pkg").exists());
    // Dossier absent : pas de panique.
    purge_cache(&d.join("absent"), None);
}

#[test]
fn failed_download_stays_offered_with_its_reason() {
    let mut s = super::UpdateState::new("0.1.0".into(), super::UpdatePhase::Downloading);
    super::state::after_download_failure(&mut s, "Réseau coupé.".into());
    assert_eq!(s.phase, super::UpdatePhase::Available);
    assert_eq!(s.message.as_deref(), Some("Réseau coupé."));
}

#[test]
fn ctl_ne_garde_que_le_chemin_du_paquet() {
    // UpdateCtl ne porte plus que le chemin du paquet (aucun Vec<u8> en mémoire).
    let ctl = UpdateCtl::new("0.1.0".into(), false, false, None, std::env::temp_dir().join("cubelink-test-update"));
    assert!(lock(&ctl.pkg).is_none());
    *lock(&ctl.state) = UpdateState {
        phase: UpdatePhase::Ready,
        version: Some("0.2.0".into()),
        ..UpdateState::new("0.1.0".into(), UpdatePhase::Idle)
    };
    assert_eq!(ctl.snapshot().phase, UpdatePhase::Ready);
}

#[test]
fn messages() {
    assert!(packaged_message(Packager::Nix).contains("Nix"));
    assert!(packaged_message(Packager::Nix).contains("flake"));
    // .rpm = asset de la release, pas de dépôt dnf : aucune promesse de mise à jour par le gestionnaire de paquets.
    let autre = packaged_message(Packager::Autre);
    assert!(
        autre.contains("release")
            && autre.contains(".rpm")
            && !autre.contains("dnf")
            && !autre.contains("mets à jour ton paquet")
    );
    assert!(install_failed_message(true).contains(RELEASE_URL));
    assert!(!install_failed_message(false).contains("http"));
}

fn etat(phase: UpdatePhase) -> UpdateState {
    UpdateState::new("0.1.0".into(), phase)
}

#[test]
fn controle_de_fond_sans_nouveaute_donne_a_jour_et_date() {
    let mut s = etat(UpdatePhase::Checking);
    after_no_update(&mut s, 1_700_000_000);
    assert_eq!((s.phase, s.last_checked), (UpdatePhase::UpToDate, Some(1_700_000_000)));
}

#[test]
fn echec_de_fond_garde_l_etat_precedent() {
    // Contrôle de fond raté après un « à jour » : on ne retombe pas sur « aucune vérification ».
    let mut prev = etat(UpdatePhase::UpToDate);
    prev.last_checked = Some(42);
    let mut s = prev.clone();
    s.phase = UpdatePhase::Checking;
    after_failure(&mut s, &prev, false, "x".into());
    assert_eq!((s.phase, s.last_checked, s.message), (UpdatePhase::UpToDate, Some(42), None));
    // Avant tout contrôle : reste `idle`, sans date.
    let prev = etat(UpdatePhase::Idle);
    let mut s = etat(UpdatePhase::Checking);
    after_failure(&mut s, &prev, false, "x".into());
    assert_eq!((s.phase, s.last_checked), (UpdatePhase::Idle, None));
    // Version trouvée mais gérée ailleurs : le message d'origine revient.
    let mut prev = etat(UpdatePhase::AvailableManual);
    prev.message = Some("m".into());
    let mut s = etat(UpdatePhase::Checking);
    after_failure(&mut s, &prev, false, "x".into());
    assert_eq!((s.phase, s.message.as_deref()), (UpdatePhase::AvailableManual, Some("m")));
}

#[test]
fn echec_manuel_montre_l_erreur() {
    let mut s = etat(UpdatePhase::Checking);
    after_failure(&mut s, &etat(UpdatePhase::UpToDate), true, "boum".into());
    assert_eq!((s.phase, s.message.as_deref()), (UpdatePhase::Error, Some("boum")));
}

#[test]
fn store_ne_dit_jamais_a_jour_mais_le_mode_test_si() {
    assert_eq!(disabled_phase(true), UpdatePhase::ManagedByStore);
    assert_eq!(disabled_phase(false), UpdatePhase::UpToDate, "les E2E simulés attendent `up_to_date`");
    let tmp = std::env::temp_dir().join("cubelink-test-update");
    // Store : état initial géré par le Store dès le démarrage (rien n'est vérifié, donc pas de « aucune vérification »).
    let store = UpdateCtl::new("0.1.0".into(), false, true, None, tmp.clone());
    assert!(store.disabled && store.store);
    assert_eq!(store.snapshot().phase, UpdatePhase::ManagedByStore);
    // Mode test : état initial inchangé.
    let test = UpdateCtl::new("0.1.0".into(), true, false, None, tmp);
    assert!(test.disabled && !test.store);
    assert_eq!(test.snapshot().phase, UpdatePhase::Idle);
}

#[test]
fn phase_et_date_serialisees_pour_le_front() {
    let mut s = etat(UpdatePhase::ManagedByStore);
    s.last_checked = Some(7);
    let j = serde_json::to_value(&s).unwrap();
    assert_eq!(j["phase"], "managed_by_store");
    assert_eq!(j["last_checked"], 7);
    assert!(serde_json::to_value(etat(UpdatePhase::Idle)).unwrap()["last_checked"].is_null());
}

#[test]
fn erreurs_classees_par_famille() {
    use super::failure::FailureKind::*;
    assert_eq!(classify("The signature abc could not be decoded"), Signature);
    assert_eq!(classify("error sending request for url (https://github.com/x/latest.json)"), Network);
    assert_eq!(classify("dns error: failed to lookup address"), Network);
    assert_eq!(classify("operation timed out"), Network);
    // Le serveur répond mais n'a rien d'utilisable : pas un problème de connexion.
    assert_eq!(classify("the platform `linux-x86_64` was not found in the response `platforms` object"), NoRelease);
    assert_eq!(classify("Could not fetch a valid release JSON from the remote"), NoRelease);
    assert_eq!(classify("HTTP status client error (404 Not Found) for url (https://x)"), NoRelease);
    assert_eq!(classify("expected value at line 1 column 1"), NoRelease);
    assert_eq!(classify("quelque chose d'inattendu"), Unknown);
    assert!(!friendly(&"quelque chose d'inattendu").contains("connexion"));
    assert!(!friendly(&"the platform `x` was not found in the response").contains("connexion"));
    assert!(friendly(&"error sending request").contains("connexion"));
    assert!(friendly(&"bad signature").contains("signature"));
}

/// Vraies erreurs : types du plugin et refus de connexion réel (port loopback fermé), pas seulement des chaînes recopiées.
#[test]
fn vraies_erreurs_du_plugin_et_du_reseau() {
    use tauri_plugin_updater::Error;
    assert_eq!(classify(&Error::ReleaseNotFound.to_string()), FailureKind::NoRelease);
    assert_eq!(classify(&Error::TargetNotFound("linux-x86_64".into()).to_string()), FailureKind::NoRelease);
    assert_eq!(classify(&Error::TargetsNotFound(vec!["linux-x86_64".into()]).to_string()), FailureKind::NoRelease);
    let json = Error::Serialization(serde_json::from_str::<serde_json::Value>("").unwrap_err());
    assert_eq!(classify(&json.to_string()), FailureKind::NoRelease, "{json}");
    // Un port gardé ouvert sans jamais répondre : libéré, il pouvait être repris par un autre test en parallèle (qui
    // répondait 404, classé « pas de version »).
    let muet = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = muet.local_addr().unwrap().port();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let err = rt
        .block_on(async {
            let client = reqwest::Client::builder().timeout(std::time::Duration::from_millis(300)).build().unwrap();
            client.get(format!("http://127.0.0.1:{port}/latest.json")).send().await
        })
        .unwrap_err();
    drop(muet);
    assert_eq!(classify(&err.to_string()), FailureKind::Network);
}
