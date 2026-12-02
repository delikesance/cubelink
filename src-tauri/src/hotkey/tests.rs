use super::*;

#[test]
fn etat_du_jeu_depuis_launch_state() {
    assert_eq!(running_after("running"), Some(true));
    assert_eq!(running_after("exited"), Some(false));
    assert_eq!(running_after("failed"), Some(false));
    assert_eq!(running_after("preparing"), None);
}

#[test]
fn etat_du_jeu_depuis_la_charge_utile() {
    let p = |s: &str| serde_json::json!({ "id": "x", "state": s, "message": "" });
    assert_eq!(running_from_payload(&p("running")), Some(true));
    assert_eq!(running_from_payload(&p("exited")), Some(false));
    assert_eq!(running_from_payload(&p("failed")), Some(false));
    assert_eq!(running_from_payload(&p("preparing")), None);
    assert_eq!(running_from_payload(&serde_json::json!({ "state": 3 })), None);
    assert_eq!(running_from_payload(&serde_json::json!("running")), None);
}

#[test]
fn raccourcis_valides_et_invalides() {
    for ok in ["Ctrl+Shift+C", "Alt+F9", "F8", "CommandOrControl+Shift+K", "Ctrl+Alt+Space"] {
        assert!(validate_hotkey(ok).is_ok(), "{ok}");
    }
    for bad in ["", "Ctrl+Shift+", "Ctrl+Pas", "C", "Espace", "Ctrl+A+B"] {
        let e = validate_hotkey(bad).unwrap_err();
        assert!(e.contains("raccourci"), "{bad}: {e}");
    }
}

#[test]
fn hotkey_available_exige_les_trois_conditions() {
    for bits in 0..8u8 {
        let (e, s, r) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
        assert_eq!(hotkey_available(e, s, r), bits == 7, "enabled={e} staged={s} running={r}");
    }
}

#[test]
fn notification_sans_raccourci_quand_il_n_est_pas_enregistre() {
    let v = serde_json::json!({"name": "Alex"});
    // (panneau désactivé), (hors Scène / repli), (jeu non lancé) : le texte ne cite pas le raccourci.
    for (e, s, r) in [(false, true, true), (true, false, true), (true, true, false)] {
        let hk = hotkey_available(e, s, r).then_some("Ctrl+Shift+C");
        let (_, b) = invite_notification(&v, hk).unwrap();
        assert!(b.contains("Ouvre Cubelink") && !b.contains("Ctrl+Shift+C"), "{e} {s} {r}: {b}");
    }
    let hk = hotkey_available(true, true, true).then_some("Ctrl+Shift+C");
    assert!(invite_notification(&v, hk).unwrap().1.contains("Ctrl+Shift+C"));
}

#[test]
fn notification_de_demande_a_rejoindre() {
    let v = serde_json::json!({"public_key": "ab", "name": "Alex", "received_at": 1, "expires_at": 121});
    let (t, b) = join_request_notification(&v, None).unwrap();
    assert_eq!(t, "Demande à rejoindre");
    assert_eq!(b, "Alex veut rejoindre ta partie. Ouvre Cubelink pour répondre.");
    let (_, b) = join_request_notification(&v, Some("Ctrl+Shift+C")).unwrap();
    assert_eq!(b, "Alex veut rejoindre ta partie. Appuie sur Ctrl+Shift+C en jeu pour répondre.");
    assert!(join_request_notification(&serde_json::json!({"public_key": "ab"}), None).is_none());
    assert!(join_request_notification(&serde_json::json!({"name": " \n "}), None).is_none());
    let long = serde_json::json!({"name": "a".repeat(500)});
    assert!(join_request_notification(&long, Some("F9")).unwrap().1.len() < 160);
}

#[test]
fn notification_d_invitation() {
    let v = serde_json::json!({"name": "Alex", "world_name": "Survie"});
    let (t, b) = invite_notification(&v, Some("Ctrl+Shift+C")).unwrap();
    assert_eq!(t, "Alex t'invite à rejoindre son monde");
    assert!(b.contains("Survie") && b.contains("Ctrl+Shift+C"));
    let (_, b) = invite_notification(&v, None).unwrap();
    assert!(b.contains("Survie") && !b.contains("Ctrl") && b.contains("Ouvre Cubelink"));
    assert!(invite_notification(&serde_json::json!({"world_name": "x"}), Some("F9")).is_none());
    assert!(invite_notification(&serde_json::json!({"name": "  "}), Some("F9")).is_none());
    let long = serde_json::json!({"name": "a".repeat(500)});
    assert!(invite_notification(&long, Some("F9")).unwrap().0.len() < 100);
}

#[test]
fn notification_de_demande_d_ami() {
    let v = serde_json::json!({"public_key": "ab", "name": "Léa", "verify_code": "123456", "received_at": 1});
    let (t, b) = friend_request_notification(&v).unwrap();
    assert_eq!(t, "Demande d'ami");
    assert_eq!(b, "Léa veut t'ajouter en ami. Ouvre Cubelink pour répondre.");
    assert!(!b.contains("123456") && !b.contains("ab veut"), "ni code de vérification ni clé : {b}");
    assert!(friend_request_notification(&serde_json::json!({"public_key": "ab"})).is_none());
    assert!(friend_request_notification(&serde_json::json!({"name": " \n "})).is_none());
    let sale = serde_json::json!({"name": "Al\u{0007}ex\n"});
    assert_eq!(
        friend_request_notification(&sale).unwrap().1,
        "Alex veut t'ajouter en ami. Ouvre Cubelink pour répondre."
    );
    let long = serde_json::json!({"name": "a".repeat(500)});
    assert!(friend_request_notification(&long).unwrap().1.len() < 120);
}

#[test]
fn notification_de_liaison_perdue() {
    let lost = serde_json::json!({"state": "lost", "friend_public_key": "ab"});
    let (t, b) = tunnel_lost_notification(&lost).unwrap();
    assert_eq!(t, "Connexion perdue");
    assert!(b.contains("Ouvre Cubelink"));
    for s in ["ok", "reconnecting", "closed"] {
        assert!(tunnel_lost_notification(&serde_json::json!({"state": s})).is_none(), "{s}");
    }
    // Limitée par ami (clé `friend_public_key`).
    let l = NotifyLimiter::default();
    let t0 = Instant::now();
    assert!(plan_notification(&l, Kind::TunnelLost, &lost, None, t0).is_some());
    assert!(plan_notification(&l, Kind::TunnelLost, &lost, None, t0 + Duration::from_secs(1)).is_none());
}

#[test]
fn limiteur_un_par_pair_et_par_minute() {
    let l = NotifyLimiter::default();
    let t0 = Instant::now();
    assert!(l.allow(Kind::Request, "a", t0));
    assert!(!l.allow(Kind::Request, "a", t0 + Duration::from_secs(1)));
    assert!(!l.allow(Kind::Request, "a", t0 + Duration::from_secs(59)));
    // Un autre pair, ou un autre type pour le même pair, passe.
    assert!(l.allow(Kind::Request, "b", t0 + Duration::from_secs(2)));
    assert!(l.allow(Kind::JoinRequest, "a", t0 + Duration::from_secs(3)));
    // Une minute plus tard, le pair est de nouveau notifié.
    assert!(l.allow(Kind::Request, "a", t0 + Duration::from_secs(61)));
}

#[test]
fn limiteur_plafond_global_et_cle_vide() {
    let l = NotifyLimiter::default();
    let t0 = Instant::now();
    // Des clés toutes différentes : le plafond global coupe la rafale.
    for i in 0..NOTIFY_GLOBAL_MAX {
        assert!(l.allow(Kind::Request, &format!("k{i}"), t0), "{i}");
    }
    assert!(!l.allow(Kind::Request, "autre", t0 + Duration::from_secs(5)));
    // Les demandes d'ami ont leur propre plafond : celles des amis passent encore, jusqu'au leur.
    for i in 0..NOTIFY_GLOBAL_MAX {
        assert!(l.allow(Kind::JoinRequest, &format!("j{i}"), t0 + Duration::from_secs(5)), "{i}");
    }
    assert!(!l.allow(Kind::JoinRequest, "encore", t0 + Duration::from_secs(5)));
    assert!(!l.allow(Kind::TunnelLost, "encore", t0 + Duration::from_secs(5)));
    assert!(l.allow(Kind::Request, "autre", t0 + Duration::from_secs(61)));
    // Sans clé : pas de limite par pair, seulement le plafond global.
    let l = NotifyLimiter::default();
    for _ in 0..NOTIFY_GLOBAL_MAX {
        assert!(l.allow(Kind::Request, "", t0));
    }
    assert!(!l.allow(Kind::Request, "", t0));
}

#[test]
fn limiteur_purge_et_refus_ne_consomment_pas() {
    let l = NotifyLimiter::default();
    let t0 = Instant::now();
    for i in 0..NOTIFY_GLOBAL_MAX {
        assert!(l.allow(Kind::Request, &format!("k{i}"), t0));
    }
    let t1 = t0 + Duration::from_secs(120);
    assert!(l.allow(Kind::Request, "nouveau", t1));
    {
        let st = lock(&l.inner);
        assert_eq!(st.per_peer.len(), 1, "les entrées expirées sont purgées");
        assert_eq!(st.global[0].len(), 1);
    }
    // Un refus (même pair) ne rallonge pas sa fenêtre : il repasse 60 s après la première notification.
    assert!(!l.allow(Kind::Request, "nouveau", t1 + Duration::from_secs(50)));
    assert!(l.allow(Kind::Request, "nouveau", t1 + Duration::from_secs(61)));
}

#[test]
fn plan_limite_les_trois_sortes_par_pair() {
    let l = NotifyLimiter::default();
    let t0 = Instant::now();
    let req = serde_json::json!({"public_key": "ab", "name": "Léa", "verify_code": "123456"});
    let join = serde_json::json!({"public_key": "ab", "name": "Léa"});
    let inv = serde_json::json!({"public_key": "ab", "name": "Léa", "world_name": "Survie"});
    assert!(plan_notification(&l, Kind::Request, &req, None, t0).is_some());
    assert!(plan_notification(&l, Kind::Request, &req, None, t0).is_none(), "spam de demandes d'ami");
    assert!(plan_notification(&l, Kind::JoinRequest, &join, None, t0).is_some());
    assert!(plan_notification(&l, Kind::JoinRequest, &join, None, t0).is_none());
    assert!(plan_notification(&l, Kind::Invite, &inv, Some("F9"), t0).is_some());
    assert!(plan_notification(&l, Kind::Invite, &inv, Some("F9"), t0).is_none());
    // Une charge inutilisable ne consomme pas de quota.
    let l = NotifyLimiter::default();
    assert!(plan_notification(&l, Kind::Request, &serde_json::json!({"public_key": "ab"}), None, t0).is_none());
    assert!(plan_notification(&l, Kind::Request, &req, None, t0).is_some());
}

#[test]
fn cible_du_clic() {
    assert_eq!(click_target(Some("Demande à rejoindre")), ClickTarget::Panel);
    let (t, _) = invite_notification(&serde_json::json!({"name": "Léa"}), None).unwrap();
    assert_eq!(click_target(Some(&t)), ClickTarget::Panel);
    let (t, _) = friend_request_notification(&serde_json::json!({"name": "Léa"})).unwrap();
    assert_eq!(click_target(Some(&t)), ClickTarget::Home);
    assert_eq!(click_target(Some("Cubelink reste ouvert en arrière-plan")), ClickTarget::Home);
    assert_eq!(click_target(None), ClickTarget::Home);
}

#[test]
fn evenements_ecoutes() {
    assert_eq!(Kind::Invite.event(), "friend://invite");
    assert_eq!(Kind::Request.event(), "friend://request");
    assert_eq!(Kind::JoinRequest.event(), "friend://join_request");
}
