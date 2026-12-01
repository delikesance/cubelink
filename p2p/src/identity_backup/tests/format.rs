//! Format du conteneur : aller-retour, phrase de passe, altérations et paramètres hostiles.

use super::support::{export, key, setup, FAST, PASS};
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::identity_backup::apply::apply_pending_import;
use crate::identity_backup::crypto::{decrypt_backup, seal};
use crate::identity_backup::export::export_identity_with;
use crate::identity_backup::stage::{has_pending_import, stage_import};
use crate::identity_backup::{BackupError, BackupPayload, HEADER_LEN, PENDING_DIR};

#[test]
fn roundtrip_restores_same_key_and_friends() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);

    let dst = tempfile::tempdir().unwrap();
    let pk = stage_import(dst.path(), &file, PASS).unwrap();
    assert_eq!(pk, id.public_key_hex());
    assert!(has_pending_import(dst.path()));
    assert!(apply_pending_import(dst.path(), None).unwrap());
    assert!(!dst.path().join(PENDING_DIR).exists());

    let id2 = Identity::load_or_create(dst.path()).unwrap();
    assert_eq!(id2.public_key_hex(), id.public_key_hex());
    let db2 = FriendsDb::open(dst.path().join("friends.db")).unwrap();
    assert_eq!(db2.list_friends().unwrap(), db.list_friends().unwrap());
}

#[test]
fn export_returns_public_key_and_file_has_no_plaintext_secret() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let file = export(d.path(), &id, &db, PASS);
    let raw = std::fs::read(&file).unwrap();
    assert_eq!(&raw[..4], b"CLID");
    let secret_hex = hex::encode(id.secret_bytes());
    let hay = String::from_utf8_lossy(&raw);
    assert!(!hay.contains(&secret_hex) && !hay.contains("Alice"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn export_refuses_short_passphrase_and_directory() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let out = d.path().join("x.cubelink-id");
    assert!(matches!(export_identity_with(&id, &db, d.path(), "court", &out, FAST), Err(BackupError::WeakPassphrase)));
    assert!(!out.exists());
    assert!(matches!(export_identity_with(&id, &db, d.path(), PASS, d.path(), FAST), Err(BackupError::Invalid(_))));
}

#[test]
fn export_leaves_no_scratch_files_and_overwrites() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let scratch = d.path().join("scratch");
    let out = d.path().join("a.cubelink-id");
    export_identity_with(&id, &db, &scratch, PASS, &out, FAST).unwrap();
    export_identity_with(&id, &db, &scratch, PASS, &out, FAST).unwrap();
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    assert!(std::fs::read_dir(d.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
}

#[test]
fn wrong_passphrase_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let bytes = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    assert!(matches!(decrypt_backup(&bytes, "une autre phrase"), Err(BackupError::BadPassphraseOrCorrupt)));
}

#[test]
fn unicode_equivalent_passphrases_match() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let composed = "été passé là-bas";
    let decomposed = "e\u{301}te\u{301} passe\u{301} la\u{300}-bas";
    let bytes = std::fs::read(export(d.path(), &id, &db, composed)).unwrap();
    assert!(decrypt_backup(&bytes, decomposed).is_ok());
}

#[test]
fn every_zone_tampered_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let bytes = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    assert!(decrypt_backup(&bytes, PASS).is_ok());
    // Octet par zone : version et KDF (refusés avant tout calcul), paramètres, sel, nonce, corps, étiquette.
    for at in [0usize, 4, 5, 6, 10, 14, 18, 34, 58, bytes.len() / 2, bytes.len() - 1] {
        let mut b = bytes.clone();
        b[at] ^= 0x01;
        assert!(decrypt_backup(&b, PASS).is_err(), "octet {at} altéré accepté");
    }
}

#[test]
fn truncated_empty_and_foreign_files_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let bytes = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    assert!(matches!(decrypt_backup(&[], PASS), Err(BackupError::NotABackup)));
    assert!(matches!(
        decrypt_backup(b"PK\x03\x04 pas une sauvegarde du tout, un zip peut-etre......", PASS),
        Err(BackupError::NotABackup)
    ));
    assert!(matches!(decrypt_backup(&bytes[..HEADER_LEN], PASS), Err(BackupError::NotABackup)));
    assert!(decrypt_backup(&bytes[..bytes.len() - 1], PASS).is_err());
    assert!(decrypt_backup(&bytes[..bytes.len() / 2], PASS).is_err());
}

#[test]
fn unknown_version_is_reported_before_any_kdf() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let mut bytes = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    bytes[4] = 2;
    assert!(matches!(decrypt_backup(&bytes, PASS), Err(BackupError::UnsupportedVersion(2))));
}

#[test]
fn hostile_kdf_params_are_refused_without_allocating() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let mut bytes = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    bytes[6..10].copy_from_slice(&u32::MAX.to_le_bytes()); // m_cost = 4 Tio
    let t = std::time::Instant::now();
    assert!(matches!(decrypt_backup(&bytes, PASS), Err(BackupError::BadPassphraseOrCorrupt)));
    assert!(t.elapsed() < std::time::Duration::from_secs(2));
    let mut bytes2 = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    bytes2[10..14].copy_from_slice(&1000u32.to_le_bytes()); // t_cost
    assert!(decrypt_backup(&bytes2, PASS).is_err());
}

#[test]
fn two_exports_differ() {
    let d = tempfile::tempdir().unwrap();
    let (id, db) = setup(d.path());
    let a = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    let b = std::fs::read(export(d.path(), &id, &db, PASS)).unwrap();
    assert_ne!(a, b);
    assert_ne!(a[18..58], b[18..58], "sel et nonce aléatoires");
}

#[test]
fn inconsistent_public_key_is_refused_at_staging() {
    let d = tempfile::tempdir().unwrap();
    let payload =
        BackupPayload { identity_key: hex::encode([7u8; 32]), public_key: key('0'), created_at: 1, friends_db: None };
    let sealed = seal(&serde_json::to_vec(&payload).unwrap(), PASS, FAST).unwrap();
    let f = d.path().join("faux.cubelink-id");
    std::fs::write(&f, sealed).unwrap();
    let p2p = d.path().join("p2p");
    assert!(matches!(stage_import(&p2p, &f, PASS), Err(BackupError::Invalid(_))));
    assert!(!p2p.join(PENDING_DIR).exists());
}

#[test]
fn payload_debug_hides_secret() {
    let p =
        BackupPayload { identity_key: hex::encode([5u8; 32]), public_key: key('1'), created_at: 0, friends_db: None };
    assert!(!format!("{p:?}").contains(&hex::encode([5u8; 32])));
}
