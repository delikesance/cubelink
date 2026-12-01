use crate::p2p_backend::{HostManifest, ProgressFn, TransferControl};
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
    use super::types::{join_warnings, JoinWarning};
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
    use super::failure::utc_now;
    use super::{failure_message, technical_details, Stage};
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
    assert!(
        failure_message(&Error::Io(std::io::Error::from_raw_os_error(112)), Stage::Receive).contains("disque plein")
    );
    let bad = Error::Integrity { expected: "a".into(), actual: "b".into() };
    assert!(failure_message(&bad, Stage::Receive).contains("fichier corrompu"));
    assert!(failure_message(&Error::Network("x".into()), Stage::Receive).contains("l'ami s'est déconnecté"));
    assert!(!failure_message(&Error::Network("x".into()), Stage::Install).contains("l'ami"));
    assert!(
        failure_message(&Error::NotFound("Java 21 introuvable".into()), Stage::Install).contains("Java introuvable")
    );
}
