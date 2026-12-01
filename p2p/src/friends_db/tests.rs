use std::path::Path;
use std::time::Duration;

use core_lib::types::{Error, Friend, FriendRequest, TrustLevel, VerifyCode};
use rusqlite::Connection;

use super::schema::{migrate, MIGRATIONS};
use super::{Direction, FriendsDb, PeerAddr, MAX_PEER_ADDRS, SCHEMA_VERSION};

fn key(n: u32) -> String {
    format!("{n:064x}")
}

fn friend(n: u32, name: &str) -> Friend {
    Friend { public_key: key(n), name: name.into(), trust: TrustLevel::Ask, added_at: 100 }
}

fn req(n: u32, name: &str, at: i64) -> FriendRequest {
    FriendRequest {
        public_key: key(n),
        name: name.into(),
        verify_code: VerifyCode("3F9A · C21B · 77D0 · 5E14".into()),
        received_at: at,
    }
}

#[test]
fn friends_crud() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.add_friend(&friend(1, "Zed")).unwrap();
    d.add_friend(&friend(2, "alice")).unwrap();
    assert!(d.is_friend(&key(1)).unwrap());
    assert!(!d.is_friend(&key(3)).unwrap());
    assert_eq!(d.get_friend(&key(2)).unwrap().unwrap().name, "alice");
    assert_eq!(d.get_friend(&key(3)).unwrap(), None);
    let names: Vec<_> = d.list_friends().unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["alice", "Zed"]);
    d.set_trust(&key(1), TrustLevel::Always).unwrap();
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().trust, TrustLevel::Always);
    d.rename(&key(1), "Zedd").unwrap();
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().name, "Zedd");
    assert!(matches!(d.set_trust(&key(9), TrustLevel::Ask), Err(Error::NotFound(_))));
    assert!(matches!(d.rename(&key(9), "x"), Err(Error::NotFound(_))));
    assert!(d.remove_friend(&key(1)).unwrap());
    assert!(!d.remove_friend(&key(1)).unwrap());
}

#[test]
fn duplicate_friend_is_invalid() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.add_friend(&friend(1, "A")).unwrap();
    match d.add_friend(&friend(1, "B")) {
        Err(Error::Invalid(m)) => assert!(m.contains("existe déjà")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn validation() {
    let d = FriendsDb::open_in_memory().unwrap();
    for bad in ["", "abc", &"A".repeat(64), &"g".repeat(64), &"a".repeat(65)] {
        let mut f = friend(1, "x");
        f.public_key = bad.to_string();
        assert!(matches!(d.add_friend(&f), Err(Error::Invalid(_))), "{bad}");
        assert!(matches!(d.get_friend(bad), Err(Error::Invalid(_))));
    }
    for bad in ["", "   ", "a\nb", "a\u{0}b", &"é".repeat(65)] {
        assert!(matches!(d.add_friend(&friend(1, bad)), Err(Error::Invalid(_))), "{bad:?}");
    }
    d.add_friend(&friend(1, &"é".repeat(64))).unwrap();
    for bad in
        ["", "3f9a · c21b · 77d0 · 5e14", "3F9A-C21B-77D0-5E14", "3F9A · C21B · 77D0", "3F9A · C21B · 77D0 · 5E1G"]
    {
        let mut r = req(2, "x", 1);
        r.verify_code = VerifyCode(bad.into());
        assert!(matches!(d.upsert_request(&r, Direction::In), Err(Error::Invalid(_))), "{bad}");
    }
    assert_eq!(d.request_count().unwrap(), 0);
}

#[test]
fn migration_v0_to_v1() {
    let mut conn = Connection::open_in_memory().unwrap();
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, 0);
    migrate(&mut conn).unwrap();
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    // Idempotent.
    migrate(&mut conn).unwrap();
    for t in ["friends", "requests", "friend_addrs"] {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1", [t], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "{t}");
    }
    // Version future refusée.
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
    assert!(migrate(&mut conn).is_err());
}

#[test]
fn many_requests_paginate_and_search() {
    let d = FriendsDb::open_in_memory().unwrap();
    let t0 = std::time::Instant::now();
    for i in 0..1000u32 {
        d.upsert_request(&req(i, &format!("Player{i}"), i64::from(i)), Direction::In).unwrap();
    }
    assert_eq!(d.request_count().unwrap(), 1000);
    let p1 = d.list_requests(0, 50, None).unwrap();
    assert_eq!(p1.len(), 50);
    assert_eq!(p1[0].name, "Player999");
    assert!(p1.windows(2).all(|w| w[0].received_at > w[1].received_at));
    let p2 = d.list_requests(50, 50, None).unwrap();
    assert_eq!(p2[0].name, "Player949");
    assert_eq!(d.list_requests(990, 50, None).unwrap().len(), 10);
    assert!(d.list_requests(1000, 50, None).unwrap().is_empty());
    let found = d.list_requests(0, 2000, Some("PLAYER99")).unwrap();
    assert_eq!(found.len(), 11); // 99, 990..=999
    assert_eq!(d.list_requests(0, 10, Some("   ")).unwrap().len(), 10);
    assert!(t0.elapsed() < Duration::from_secs(10));
}

#[test]
fn upsert_replaces() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.upsert_request(&req(1, "Old", 1), Direction::In).unwrap();
    d.upsert_request(&req(1, "New", 5), Direction::Out).unwrap();
    assert_eq!(d.request_count().unwrap(), 1);
    let l = d.list_requests(0, 10, None).unwrap();
    assert_eq!((l[0].name.as_str(), l[0].received_at), ("New", 5));
}

#[test]
fn refuse_all() {
    let d = FriendsDb::open_in_memory().unwrap();
    for i in 0..10 {
        d.upsert_request(&req(i, "n", 1), Direction::In).unwrap();
    }
    assert!(d.remove_request(&key(0)).unwrap());
    assert!(!d.remove_request(&key(0)).unwrap());
    assert_eq!(d.remove_all_requests().unwrap(), 9);
    assert_eq!(d.remove_all_requests().unwrap(), 0);
    assert_eq!(d.request_count().unwrap(), 0);
}

#[test]
fn remove_incoming_keeps_outgoing() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.upsert_request(&req(1, "a", 1), Direction::In).unwrap();
    d.upsert_request(&req(2, "b", 1), Direction::In).unwrap();
    d.upsert_request(&req(3, "c", 1), Direction::Out).unwrap();
    assert_eq!(d.remove_incoming_requests().unwrap(), 2);
    assert_eq!(d.remove_incoming_requests().unwrap(), 0);
    assert_eq!(d.request_count().unwrap(), 1);
}

#[test]
fn accept_is_atomic() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.upsert_request(&req(1, "Bob", 1), Direction::In).unwrap();
    let f = d.accept_request(&key(1)).unwrap();
    assert_eq!((f.name.as_str(), f.trust.clone()), ("Bob", TrustLevel::Ask));
    assert!(d.is_friend(&key(1)).unwrap());
    assert_eq!(d.request_count().unwrap(), 0);
    assert!(matches!(d.accept_request(&key(1)), Err(Error::NotFound(_))));
    // Déjà ami : erreur, et la demande est conservée (rollback).
    d.upsert_request(&req(1, "Bob2", 2), Direction::In).unwrap();
    assert!(matches!(d.accept_request(&key(1)), Err(Error::Invalid(_))));
    assert_eq!(d.request_count().unwrap(), 1);
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().name, "Bob");
}

#[test]
fn sql_injection_is_inert() {
    let d = FriendsDb::open_in_memory().unwrap();
    let evil = "'; DROP TABLE friends;--";
    d.add_friend(&friend(1, evil)).unwrap();
    d.upsert_request(&req(2, evil, 1), Direction::In).unwrap();
    assert_eq!(d.list_requests(0, 10, Some(evil)).unwrap().len(), 1);
    assert!(d.list_requests(0, 10, Some("' OR '1'='1")).unwrap().is_empty());
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().name, evil);
    assert_eq!(d.list_friends().unwrap().len(), 1);
    d.rename(&key(1), evil).unwrap();
}

#[test]
fn like_wildcards_are_literal() {
    let d = FriendsDb::open_in_memory().unwrap();
    d.upsert_request(&req(1, "100%_real", 1), Direction::In).unwrap();
    d.upsert_request(&req(2, "100abcreal", 2), Direction::In).unwrap();
    d.upsert_request(&req(3, "back\\slash", 3), Direction::In).unwrap();
    assert_eq!(d.list_requests(0, 10, Some("%")).unwrap().len(), 1);
    assert_eq!(d.list_requests(0, 10, Some("_")).unwrap().len(), 1);
    assert_eq!(d.list_requests(0, 10, Some("0%_r")).unwrap().len(), 1);
    assert_eq!(d.list_requests(0, 10, Some("\\")).unwrap().len(), 1);
    assert_eq!(d.list_requests(0, 10, Some("100")).unwrap().len(), 2);
}

#[test]
fn persists_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("friends.db");
    {
        let d = FriendsDb::open(&path).unwrap();
        d.add_friend(&friend(1, "A")).unwrap();
        d.set_trust(&key(1), TrustLevel::Always).unwrap();
        d.upsert_request(&req(2, "B", 7), Direction::Out).unwrap();
    }
    let d = FriendsDb::open(&path).unwrap();
    assert_eq!(d.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().trust, TrustLevel::Always);
    assert_eq!(d.list_requests(0, 10, None).unwrap()[0].received_at, 7);
}

#[test]
fn migration_v1_to_v2_keeps_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("friends.db");
    {
        // Base telle que l'écrivait la version 1 du schéma.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "INSERT INTO friends (public_key, name, trust, added_at) VALUES (?1, 'Ancien', 'always', 5)",
            [key(1)],
        )
        .unwrap();
    }
    let d = FriendsDb::open(&path).unwrap();
    assert_eq!(d.schema_version().unwrap(), 2);
    assert_eq!(d.get_friend(&key(1)).unwrap().unwrap().name, "Ancien");
    assert_eq!(d.get_friend_addr(&key(1)).unwrap(), None);
    assert!(d.set_friend_addr(&key(1), &PeerAddr { relay: None, addrs: vec!["127.0.0.1:1".into()] }).unwrap());
}

#[test]
fn friend_addr_roundtrip_update_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("friends.db");
    let a1 = PeerAddr {
        relay: Some("https://relay.example./".into()),
        addrs: vec!["10.0.0.2:4000".into(), "[::1]:9".into()],
    };
    {
        let d = FriendsDb::open(&path).unwrap();
        d.add_friend(&friend(1, "A")).unwrap();
        assert!(d.set_friend_addr(&key(1), &a1).unwrap());
        assert!(!d.set_friend_addr(&key(1), &a1).unwrap(), "inchangé : pas d'écriture");
        // Vide : n'écrase rien.
        assert!(!d.set_friend_addr(&key(1), &PeerAddr::default()).unwrap());
    }
    let d = FriendsDb::open(&path).unwrap();
    assert_eq!(d.get_friend_addr(&key(1)).unwrap(), Some(a1.clone()));
    // Mise à jour : remplace.
    let a2 = PeerAddr { relay: None, addrs: vec!["10.0.0.3:5".into()] };
    assert!(d.set_friend_addr(&key(1), &a2).unwrap());
    assert_eq!(d.list_friend_addrs().unwrap(), vec![(key(1), a2)]);
    // Entrées invalides filtrées et bornées ; clé invalide refusée.
    let many: Vec<String> = (1..=20).map(|i| format!("10.0.0.{i}:1")).chain(["pas une adresse".to_string()]).collect();
    d.set_friend_addr(&key(2), &PeerAddr { relay: Some("x".repeat(300)), addrs: many }).unwrap();
    let got = d.get_friend_addr(&key(2)).unwrap().unwrap();
    assert_eq!((got.relay, got.addrs.len()), (None, MAX_PEER_ADDRS));
    assert!(d.set_friend_addr("zz", &a1).is_err());
    // Nettoyage : la clé 2 n'est ni ami ni demande ; elle disparaît, la clé 1 reste.
    assert_eq!(d.prune_friend_addrs().unwrap(), 1);
    assert!(d.get_friend_addr(&key(2)).unwrap().is_none() && d.get_friend_addr(&key(1)).unwrap().is_some());
    // Une demande sortante conserve son adresse ; supprimer l'ami efface la sienne.
    d.upsert_request(&req(3, "C", 1), Direction::Out).unwrap();
    d.set_friend_addr(&key(3), &a1).unwrap();
    assert_eq!(d.prune_friend_addrs().unwrap(), 0);
    assert!(d.remove_friend(&key(1)).unwrap());
    assert!(d.get_friend_addr(&key(1)).unwrap().is_none());
}

/// Fichiers de la base encore ouverts par ce processus (Linux : lecture de `/proc/self/fd`).
#[cfg(target_os = "linux")]
fn open_db_files(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|p| p.starts_with(dir))
        .collect()
}

/// Une connexion ouverte bloque renommage et remplacement du fichier sous Windows : `close` doit la libérer même
/// si d'autres `Arc` de la base sont encore vivants (tâches de fond, états qui ne se détruisent pas).
#[test]
#[cfg(target_os = "linux")]
fn close_releases_the_file_even_while_shared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("friends.db");
    let d = std::sync::Arc::new(FriendsDb::open(&path).unwrap());
    let autre = d.clone();
    d.add_friend(&friend(1, "A")).unwrap();
    assert!(!open_db_files(dir.path()).is_empty(), "précondition : la base tient le fichier");
    d.close();
    assert!(open_db_files(dir.path()).is_empty(), "{:?}", open_db_files(dir.path()));
    // Le fichier peut être renommé et rouvert : les données écrites y sont (checkpoint à la fermeture).
    std::fs::rename(&path, dir.path().join("friends.db.bak")).unwrap();
    assert!(autre.list_friends().is_err(), "une base fermée ne répond plus");
    let r = FriendsDb::open(dir.path().join("friends.db.bak")).unwrap();
    assert_eq!(r.list_friends().unwrap()[0].name, "A");
}
