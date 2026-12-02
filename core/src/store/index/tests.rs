use super::*;
use std::sync::Arc;

fn h(n: u32) -> String {
    format!("{n:064x}")
}

fn open_tmp() -> (tempfile::TempDir, std::path::PathBuf, StoreIndex) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("index.db");
    let idx = StoreIndex::open(&p).unwrap();
    (dir, p, idx)
}

#[test]
fn crud_and_total() {
    let (_d, _p, idx) = open_tmp();
    let a = h(0xabcdef);
    assert!(!idx.contains(&a).unwrap());
    assert_eq!(idx.get(&a).unwrap(), None);
    let rel = object_rel_path(&a).unwrap();
    idx.insert(&a, &rel, 100).unwrap();
    idx.insert(&h(2), "x/y/z", 50).unwrap();
    let e = idx.get(&a).unwrap().unwrap();
    assert_eq!((e.rel_path.as_str(), e.size, e.refs), (rel.as_str(), 100, 0));
    assert!(idx.contains(&a).unwrap());
    assert_eq!(idx.total_size().unwrap(), 150);
    assert!(idx.remove(&a).unwrap());
    assert!(!idx.remove(&a).unwrap());
    assert_eq!(idx.total_size().unwrap(), 50);
}

#[test]
fn insert_is_idempotent() {
    let (_d, _p, idx) = open_tmp();
    let a = h(1);
    idx.insert(&a, "p1", 10).unwrap();
    idx.add_ref(&a).unwrap();
    idx.insert(&a, "autre", 99).unwrap();
    let e = idx.get(&a).unwrap().unwrap();
    assert_eq!((e.rel_path.as_str(), e.size, e.refs), ("p1", 10, 1));
    assert_eq!(idx.total_size().unwrap(), 10);
}

#[test]
fn ref_counts_and_unreferenced() {
    let (_d, _p, idx) = open_tmp();
    let (a, b) = (h(1), h(2));
    idx.insert(&a, "a", 1).unwrap();
    idx.insert(&b, "b", 1).unwrap();
    assert_eq!(idx.add_ref(&a).unwrap(), 1);
    assert_eq!(idx.add_ref(&a).unwrap(), 2);
    let un = idx.unreferenced().unwrap();
    assert_eq!(un.len(), 1);
    assert_eq!(un[0].sha256, b);
    assert_eq!(idx.release_ref(&a).unwrap(), 1);
    assert_eq!(idx.release_ref(&a).unwrap(), 0);
    assert_eq!(idx.release_ref(&a).unwrap(), 0, "plancher à 0");
    assert_eq!(idx.unreferenced().unwrap().len(), 2);
    assert!(matches!(idx.add_ref(&h(9)), Err(Error::NotFound(_))));
    assert!(matches!(idx.release_ref(&h(9)), Err(Error::NotFound(_))));
}

#[test]
fn all_and_reconcile_refs() {
    let (_d, _p, idx) = open_tmp();
    let (a, b, c) = (h(1), h(2), h(3));
    for x in [&a, &b, &c] {
        idx.insert(x, "p", 1).unwrap();
    }
    // a gonflé (3 add_ref sans lien), b trop bas, c correct.
    for _ in 0..3 {
        idx.add_ref(&a).unwrap();
    }
    idx.add_ref(&c).unwrap();
    let before = idx.get(&a).unwrap().unwrap().last_used;
    let live = std::collections::HashMap::from([(b.clone(), 2u32), (c.clone(), 1u32)]);
    assert_eq!(idx.reconcile_refs(&live).unwrap(), 2);
    assert_eq!(idx.get(&a).unwrap().unwrap().refs, 0);
    assert_eq!(idx.get(&b).unwrap().unwrap().refs, 2);
    assert_eq!(idx.get(&c).unwrap().unwrap().refs, 1);
    assert_eq!(idx.get(&a).unwrap().unwrap().last_used, before, "last_used inchangé");
    assert_eq!(idx.all().unwrap().len(), 3);
    assert_eq!(idx.reconcile_refs(&live).unwrap(), 0, "idempotent");
}

#[test]
fn touch_refreshes_age_without_touching_refs() {
    let (_d, _p, idx) = open_tmp();
    let a = h(1);
    idx.insert(&a, "p", 1).unwrap();
    idx.add_ref(&a).unwrap();
    idx.lock().execute("UPDATE objects SET last_used = 0 WHERE sha256 = ?1", params![a]).unwrap();
    idx.touch(&a).unwrap();
    let e = idx.get(&a).unwrap().unwrap();
    assert!(e.last_used > 0);
    assert_eq!(e.refs, 1);
    idx.touch(&h(2)).unwrap();
}

#[test]
fn concurrent_inserts_separate_connections() {
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(dir.path().join("index.db"));
    let handles: Vec<_> = (0..8u32)
        .map(|t| {
            let p = p.clone();
            std::thread::spawn(move || {
                let idx = StoreIndex::open(&*p).unwrap();
                for i in 0..200u32 {
                    idx.insert(&h(t * 1000 + i), "p", 1).unwrap();
                    // chevauchement volontaire entre threads
                    idx.insert(&h(900_000 + i), "shared", 1).unwrap();
                    idx.add_ref(&h(900_000 + i)).unwrap();
                }
            })
        })
        .collect();
    for j in handles {
        j.join().unwrap();
    }
    let idx = StoreIndex::open(&*p).unwrap();
    assert_eq!(idx.total_size().unwrap(), 8 * 200 + 200);
    assert_eq!(idx.get(&h(900_000)).unwrap().unwrap().refs, 8);
}

#[test]
fn shared_instance_across_threads() {
    let (_d, _p, idx) = open_tmp();
    let idx = Arc::new(idx);
    let hs: Vec<_> = (0..4u32)
        .map(|t| {
            let idx = idx.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    idx.insert(&h(t * 100 + i), "p", 2).unwrap();
                }
            })
        })
        .collect();
    hs.into_iter().for_each(|j| j.join().unwrap());
    assert_eq!(idx.total_size().unwrap(), 400);
}

#[test]
fn reopen_persists() {
    let (_d, p, idx) = open_tmp();
    idx.insert(&h(5), "r", 7).unwrap();
    idx.add_ref(&h(5)).unwrap();
    drop(idx);
    let idx = StoreIndex::open(&p).unwrap();
    let e = idx.get(&h(5)).unwrap().unwrap();
    assert_eq!((e.size, e.refs), (7, 1));
    assert_eq!(idx.schema_version().unwrap(), SCHEMA_VERSION);
}

#[test]
fn migrates_old_schema() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("old.db");
    {
        let c = Connection::open(&p).unwrap();
        c.execute_batch(
            "CREATE TABLE objects (sha256 TEXT PRIMARY KEY NOT NULL, rel_path TEXT NOT NULL, size INTEGER NOT NULL);
                 PRAGMA user_version = 1;",
        )
        .unwrap();
        c.execute("INSERT INTO objects VALUES (?1, 'old/path', 42)", params![h(7)]).unwrap();
    }
    let idx = StoreIndex::open(&p).unwrap();
    assert_eq!(idx.schema_version().unwrap(), SCHEMA_VERSION);
    let e = idx.get(&h(7)).unwrap().unwrap();
    assert_eq!((e.rel_path.as_str(), e.size, e.refs), ("old/path", 42, 0));
    assert_eq!(idx.add_ref(&h(7)).unwrap(), 1);
}

#[test]
fn rejects_newer_schema() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("new.db");
    Connection::open(&p).unwrap().pragma_update(None, "user_version", 99).unwrap();
    assert!(StoreIndex::open(&p).is_err());
}

#[test]
fn invalid_hash_rejected() {
    let (_d, _p, idx) = open_tmp();
    for bad in ["", "abc", &"A".repeat(64), &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        assert!(matches!(object_rel_path(bad), Err(Error::Invalid(_))), "{bad}");
        assert!(matches!(idx.insert(bad, "p", 1), Err(Error::Invalid(_))));
        assert!(matches!(idx.get(bad), Err(Error::Invalid(_))));
        assert!(matches!(idx.add_ref(bad), Err(Error::Invalid(_))));
    }
}

#[test]
fn rel_path_layout() {
    let hash = format!("abcd{}", "0".repeat(60));
    assert_eq!(object_rel_path(&hash).unwrap(), format!("ab/cd/{hash}"));
}
