//! Changement de jeu et rejoindre un ami.

use super::*;

#[tokio::test]
async fn game_switch_verifie_avant_de_fermer_le_jeu() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    *lock(&st.game) = Some("ancien".into());
    assert!(st.game_switch("../x").await.is_err());
    assert!(st.game_switch("inconnue").await.is_err());
    let inst = st.instances.create("Neuf", "1.21.1", vanilla(), 2048).unwrap();
    // Pas connecté : refus, le jeu en cours n'est pas touché.
    let e = st.game_switch(&inst.id).await.unwrap_err();
    assert!(e.contains("connectez-vous"), "{e}");
    assert_eq!(lock(&st.game).as_deref(), Some("ancien"));
}

#[tokio::test(flavor = "multi_thread")]
async fn game_switch_attend_la_fin_du_jeu_puis_lance_la_nouvelle_instance() {
    let dir = tempfile::tempdir().unwrap();
    let (st, events) = test_state(dir.path());
    login(&st);
    let inst = st.instances.create("Neuf", "1.21.1", vanilla(), 2048).unwrap();
    *lock(&st.game) = Some("ancien".into());
    let s2 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        *lock(&s2.game) = None;
    });
    st.game_switch(&inst.id).await.unwrap();
    // Le nouveau jeu a pris le verrou et annonce sa préparation.
    let seen = lock(&events).iter().any(|(n, v)| n == "launch://state" && v["id"] == inst.id.as_str());
    let holds = lock(&st.game).as_deref() == Some(inst.id.as_str());
    assert!(seen || holds, "lancement de la nouvelle instance");
}

#[tokio::test]
async fn game_join_friend_refus_avant_de_fermer_le_jeu() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    *lock(&st.game) = Some("ancien".into());
    let key = "d".repeat(64);
    assert!(st.game_join_friend("zz", None).await.unwrap_err().contains("inconnu"));
    st.friends
        .add_friend(&core_lib::types::Friend {
            public_key: key.clone(),
            name: "Bob".into(),
            trust: core_lib::types::TrustLevel::Ask,
            added_at: 1,
        })
        .unwrap();
    assert!(st.game_join_friend(&key, Some("../x")).await.is_err());
    assert!(st.game_join_friend(&key, Some("inconnue")).await.is_err());
    assert!(st.game_join_friend(&key, None).await.unwrap_err().contains("connectez-vous"));
    login(&st);
    // Réseau indisponible : le plan échoue, le jeu en cours reste en place.
    assert!(st.game_join_friend(&key, None).await.is_err());
    assert_eq!(lock(&st.game).as_deref(), Some("ancien"));
}

/// #208 : `game_join_friend` honore « Installer ses mods sans me demander » pour les jars, pas pour les scripts.
#[tokio::test]
async fn game_join_friend_honore_la_confiance_pour_les_jars() {
    use crate::commands_join::tests::{consent_manifest, ConsentBackend};
    use core_lib::types::TrustLevel;
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    login(&st);
    let (ask, always) = ("d".repeat(64), "e".repeat(64));
    for (key, trust) in [(&ask, TrustLevel::Ask), (&always, TrustLevel::Always)] {
        st.friends
            .add_friend(&core_lib::types::Friend { public_key: key.clone(), name: "Bob".into(), trust, added_at: 1 })
            .unwrap();
    }
    let mut jar_only = consent_manifest();
    jar_only.files.retain(|f| !f.path.starts_with("kubejs/"));
    let backend = Arc::new(ConsentBackend(std::sync::Mutex::new(jar_only)));
    st.set_backend(backend.clone());
    // Ami « demander » : le jar non vérifié bloque le départ.
    let e = st.game_join_friend(&ask, None).await.unwrap_err();
    assert!(e.contains("accord"), "{e}");
    // Ami de confiance : l'accord n'est plus en cause (l'hôte simulé n'envoie rien, la préparation échoue plus loin).
    let e = st.game_join_friend(&always, None).await.unwrap_err();
    assert!(!e.contains("accord") && e.contains("préparation"), "{e}");
    // Avec un script KubeJS, même l'ami de confiance fait échouer le départ.
    *backend.0.lock().unwrap() = consent_manifest();
    let e = st.game_join_friend(&always, None).await.unwrap_err();
    assert!(e.contains("accord"), "{e}");
}
