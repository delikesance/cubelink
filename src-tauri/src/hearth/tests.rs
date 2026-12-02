use super::*;

#[test]
fn raison_de_fin_de_partie_plantage_et_suspend_gardent_la_priorite() {
    let crash = CrashInfo { code: 1, mod_hint: Some("Sodium".into()) };
    for mode in [StopMode::Normal, StopMode::Shutdown] {
        assert_eq!(release_reason(true, None, mode), ReleaseReason::Suspend);
        assert_eq!(release_reason(true, Some(&crash), mode), ReleaseReason::Suspend);
        assert_eq!(
            release_reason(false, Some(&crash), mode),
            ReleaseReason::Crashed { mod_hint: Some("Sodium".into()) }
        );
    }
    assert_eq!(release_reason(false, None, StopMode::Normal), ReleaseReason::Stopped);
    assert_eq!(release_reason(false, None, StopMode::Shutdown), ReleaseReason::Shutdown);
}

#[test]
fn world_stats_compte_les_fichiers_et_ignore_un_dossier_vide() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(world_stats(&d.path().join("absent")), None);
    std::fs::create_dir_all(d.path().join("w/region")).unwrap();
    assert_eq!(world_stats(&d.path().join("w")), None, "des dossiers vides ne sont pas un monde");
    std::fs::write(d.path().join("w/level.dat"), b"abc").unwrap();
    std::fs::write(d.path().join("w/region/r.0.0.mca"), b"12345").unwrap();
    let (newest, bytes) = world_stats(&d.path().join("w")).unwrap();
    assert_eq!(bytes, 8);
    assert!(newest > 1_600_000_000);
}

#[test]
fn un_marqueur_de_session_ancien_ou_incomplet_se_lit_quand_meme() {
    let m: SessionMarker = serde_json::from_str("{}").unwrap();
    assert_eq!((m.base, m.started_at), (None, 0));
    let m: SessionMarker = serde_json::from_str(r#"{"base":"ab","base_number":3,"started_at":7}"#).unwrap();
    assert_eq!((m.base.as_deref(), m.base_number, m.started_at), (Some("ab"), Some(3), 7));
    let g: GroupMeta = serde_json::from_str("{}").unwrap();
    assert!(g.orphans.is_empty(), "les métadonnées d'avant ce champ restent lisibles");
}

#[test]
fn joueur_qui_entre_ou_sort_seulement_depuis_un_message_de_journal() {
    assert_eq!(
        parse_player_event("[12:00:01] [Server thread/INFO]: Alice joined the game"),
        Some((true, "Alice".into()))
    );
    assert_eq!(
        parse_player_event("[12:00:01] [Server thread/INFO]: Bob_2 left the game"),
        Some((false, "Bob_2".into()))
    );
    // Un message de chat ne se fait pas passer pour une entrée.
    assert_eq!(parse_player_event("[12:00:01] [Server thread/INFO]: <Mallory> Eve joined the game"), None);
    assert_eq!(parse_player_event("[12:00:01] [Server thread/INFO]: Eve was slain"), None);
    assert_eq!(parse_player_event("[12:00:01] [Server thread/INFO]: [Rcon] Eve joined the game"), None);
    assert_eq!(parse_player_event("[12:00:01] [Server thread/INFO]: a b joined the game"), None);
}

#[test]
fn bannière_seulement_apres_sept_jours_pour_un_autre_membre() {
    // Moins de sept jours, ou jamais vu : pas de bannière.
    assert_eq!(blocking_days(false, true, Some(CONTINUE_AFTER_DAYS - 1), false), None);
    assert_eq!(blocking_days(false, true, None, false), None);
    // Sept jours et plus : « X n'est pas revenu depuis N jours ».
    assert_eq!(blocking_days(false, true, Some(CONTINUE_AFTER_DAYS), false), Some(CONTINUE_AFTER_DAYS));
    assert_eq!(blocking_days(false, true, Some(30), false), Some(30));
    // Jamais pour moi, ni pour quelqu'un qui n'est plus dans le groupe.
    assert_eq!(blocking_days(true, true, Some(30), false), None);
    assert_eq!(blocking_days(false, false, Some(30), false), None);
    // Le monde de sa version est déjà complet ici : son absence ne bloque rien, pas de bannière.
    assert_eq!(blocking_days(false, true, Some(30), true), None);
}

#[test]
fn tetes_inconnues_tentees_une_seule_fois_par_pair() {
    let (g, p, q) = (GroupId([1; 16]), [2u8; 32], [3u8; 32]);
    let id = |n: u8| VersionId([n; 32]);
    let set = |ns: &[u8]| ns.iter().map(|n| id(*n)).collect::<BTreeSet<_>>();
    let mut m = UnknownMemo::default();
    assert!(!m.claim((g, p), &set(&[])), "rien d'inconnu : rien à tenter");
    // Premier `Hello` avec une tête inconnue : on tente ; les suivants identiques ne relancent rien.
    assert!(m.claim((g, p), &set(&[33])));
    for _ in 0..5 {
        assert!(!m.claim((g, p), &set(&[33])));
    }
    // Un autre pair est indépendant.
    assert!(m.claim((g, q), &set(&[33])));
    // Une nouvelle tête inconnue : un essai de plus ; un sous-ensemble de ce qui a été tenté, non.
    assert!(m.claim((g, p), &set(&[33, 40])));
    assert!(!m.claim((g, p), &set(&[40])));
    // Pair hors ligne ou rattrapage en échec : on retente.
    m.forget(&(g, p));
    assert!(m.claim((g, p), &set(&[33])));
    // Des opérations appliquées (qui peut signer a changé) : tout le groupe est retenté.
    m.forget_group(&g);
    assert!(m.claim((g, p), &set(&[33])) && m.claim((g, q), &set(&[33])));
    // Borne : on repart de zéro plutôt que de grossir sans fin.
    let many: BTreeSet<VersionId> = (0..=255u8).map(id).collect();
    assert!(m.claim((g, p), &many));
    let fresh = VersionId([0, 1].iter().cycle().take(32).copied().collect::<Vec<u8>>().try_into().unwrap());
    assert!(m.claim((g, p), &BTreeSet::from([fresh])), "un id nouveau au-delà de la borne : essai de plus");
    assert!(!m.claim((g, p), &BTreeSet::from([fresh])));
    assert!(m.tried[&(g, p)].len() <= UnknownMemo::MAX_PER_PEER);
}

#[test]
fn taille_de_dossier_bornee_et_recursive() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("a/b")).unwrap();
    std::fs::write(d.path().join("x.bin"), [0u8; 10]).unwrap();
    std::fs::write(d.path().join("a/b/y.bin"), [0u8; 32]).unwrap();
    assert_eq!(dir_size(d.path()), 42);
    assert_eq!(dir_size(&d.path().join("absent")), 0);
}
