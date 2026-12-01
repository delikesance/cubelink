//! Mise en attente de l'import : refus des sauvegardes incohérentes ou incomplètes.

use ed25519_dalek::SigningKey;

use super::support::{setup, FAST, PASS};
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::identity_backup::apply::apply_pending_import;
use crate::identity_backup::crypto::seal;
use crate::identity_backup::stage::stage_import;
use crate::identity_backup::{BackupError, BackupPayload, KEY_FILE, PENDING_DIR};

#[test]
fn corrupt_or_future_friends_db_is_refused_and_nothing_changes() {
    let d = tempfile::tempdir().unwrap();
    let sk = SigningKey::from_bytes(&[9u8; 32]);
    let mk = |db: Vec<u8>| {
        let p = BackupPayload {
            identity_key: hex::encode([9u8; 32]),
            public_key: hex::encode(sk.verifying_key().to_bytes()),
            created_at: 1,
            friends_db: Some(data_encoding::BASE64.encode(&db)),
        };
        let f = d.path().join("b.cubelink-id");
        std::fs::write(&f, seal(&serde_json::to_vec(&p).unwrap(), PASS, FAST).unwrap()).unwrap();
        f
    };
    let p2p = d.path().join("p2p");
    std::fs::create_dir_all(&p2p).unwrap();
    // Base corrompue.
    let f = mk(b"ceci n'est pas du SQLite, loin de la".repeat(20));
    assert!(matches!(stage_import(&p2p, &f, PASS), Err(BackupError::Invalid(_))));
    // Schéma plus récent.
    let fut = d.path().join("fut.db");
    {
        let c = rusqlite::Connection::open(&fut).unwrap();
        c.pragma_update(None, "user_version", crate::friends_db::SCHEMA_VERSION + 5).unwrap();
        c.execute_batch("CREATE TABLE t(x);").unwrap();
    }
    let f = mk(std::fs::read(&fut).unwrap());
    assert!(matches!(stage_import(&p2p, &f, PASS), Err(BackupError::Invalid(_))));
    assert!(!p2p.join(PENDING_DIR).exists());
    assert!(!p2p.join(format!("{PENDING_DIR}.tmp")).exists());
}

#[test]
fn snapshot_includes_uncheckpointed_wal_rows() {
    let d = tempfile::tempdir().unwrap();
    let (_id, db) = setup(d.path());
    // Les lignes sont dans le journal WAL, pas forcément dans le fichier principal.
    let bytes = db.snapshot_bytes(&d.path().join("s")).unwrap();
    let f = d.path().join("copy.db");
    std::fs::write(&f, bytes).unwrap();
    let copy = FriendsDb::open(&f).unwrap();
    assert_eq!(copy.list_friends().unwrap().len(), 2);
}

#[test]
fn partial_staging_directory_is_never_applied() {
    let d = tempfile::tempdir().unwrap();
    let _ = Identity::load_or_create(d.path()).unwrap();
    let tmp = d.path().join(format!("{PENDING_DIR}.tmp"));
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join(KEY_FILE), [1u8; 32]).unwrap();
    assert!(!apply_pending_import(d.path(), None).unwrap());
    assert!(!tmp.exists());
}

#[test]
fn incomplete_pending_is_dropped_without_touching_the_identity() {
    let d = tempfile::tempdir().unwrap();
    let id = Identity::load_or_create(d.path()).unwrap();
    let p = d.path().join(PENDING_DIR);
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join(KEY_FILE), b"trop court").unwrap();
    assert!(apply_pending_import(d.path(), None).is_err());
    assert!(!p.exists());
    assert_eq!(Identity::load_or_create(d.path()).unwrap().public_key_hex(), id.public_key_hex());
}
