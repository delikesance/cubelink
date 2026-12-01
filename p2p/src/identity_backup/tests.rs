use super::*;
use core_lib::types::{Friend, TrustLevel};

/// Coût réduit : les tests vérifient la logique, pas la dureté d'Argon2.
const FAST: KdfParams = KdfParams { m_cost_kib: 64, t_cost: 1, parallelism: 1 };
const PASS: &str = "correct cheval pile";

fn key(c: char) -> String {
    c.to_string().repeat(64)
}

fn setup(dir: &Path) -> (Identity, FriendsDb) {
    let id = Identity::load_or_create(dir).unwrap();
    let db = FriendsDb::open(dir.join("friends.db")).unwrap();
    db.add_friend(&Friend { public_key: key('a'), name: "Alice".into(), trust: TrustLevel::Always, added_at: 42 })
        .unwrap();
    db.add_friend(&Friend { public_key: key('b'), name: "Bob é".into(), trust: TrustLevel::Ask, added_at: 43 })
        .unwrap();
    (id, db)
}

fn export(dir: &Path, id: &Identity, db: &FriendsDb, pass: &str) -> PathBuf {
    let out = dir.join("moi.cubelink-id");
    export_identity_with(id, db, dir, pass, &out, FAST).unwrap();
    out
}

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
fn apply_without_pending_is_a_noop() {
    let d = tempfile::tempdir().unwrap();
    assert!(!apply_pending_import(d.path(), None).unwrap());
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}

#[test]
fn apply_keeps_bak_of_existing_identity_and_friends() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);

    let dst = tempfile::tempdir().unwrap();
    let old = Identity::load_or_create(dst.path()).unwrap();
    let old_db = FriendsDb::open(dst.path().join("friends.db")).unwrap();
    old_db
        .add_friend(&Friend { public_key: key('c'), name: "Carole".into(), trust: TrustLevel::Ask, added_at: 1 })
        .unwrap();
    // Arrêt brutal simulé : le journal WAL et le `-shm` d'une base non fermée restent sur le disque. On les fige par
    // copie pendant que la connexion vit, puis la connexion est fermée : aucun descripteur ne reste ouvert
    // (sous Windows il bloquerait le renommage ; l'application s'exécute avant toute ouverture de la base).
    let crashed = dst.path().join("crashed");
    std::fs::create_dir_all(&crashed).unwrap();
    for n in ["friends.db", "friends.db-wal", "friends.db-shm"] {
        let _ = std::fs::copy(dst.path().join(n), crashed.join(n));
    }
    drop(old_db);
    for n in ["friends.db", "friends.db-wal", "friends.db-shm"] {
        let _ = std::fs::remove_file(dst.path().join(n));
        if crashed.join(n).exists() {
            std::fs::rename(crashed.join(n), dst.path().join(n)).unwrap();
        }
    }
    std::fs::remove_dir(&crashed).unwrap();
    assert!(dst.path().join("friends.db-wal").exists(), "précondition : un journal WAL traîne");
    assert!(open_db_files(dst.path()).is_empty(), "précondition : aucune connexion ouverte");

    stage_import(dst.path(), &file, PASS).unwrap();
    assert!(apply_pending_import(dst.path(), None).unwrap());

    let names: Vec<String> =
        std::fs::read_dir(dst.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().any(|n| n.starts_with("identity.key.bak-")), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("friends.db.bak-")), "{names:?}");
    let bak_key = names.iter().find(|n| n.starts_with("identity.key.bak-")).unwrap();
    assert_eq!(std::fs::read(dst.path().join(bak_key)).unwrap(), old.secret_bytes());
    let now = Identity::load_or_create(dst.path()).unwrap();
    assert_eq!(now.public_key_hex(), id.public_key_hex());
    let friends = FriendsDb::open(dst.path().join("friends.db")).unwrap().list_friends().unwrap();
    assert_eq!(friends.len(), 2);
    assert!(friends.iter().all(|f| f.name != "Carole"));
    // L'ancienne base, remise en place avec son journal, contient encore Carole.
    let restored = dst.path().join("old");
    std::fs::create_dir_all(&restored).unwrap();
    for n in names.iter().filter(|n| n.starts_with("friends.db")) {
        let target = n.split(".bak-").next().unwrap();
        std::fs::rename(dst.path().join(n), restored.join(target)).unwrap();
    }
    let old_friends = FriendsDb::open(restored.join("friends.db")).unwrap().list_friends().unwrap();
    assert!(old_friends.iter().any(|f| f.name == "Carole"));
}

#[test]
fn apply_is_resumable_after_a_crash() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);
    let dst = tempfile::tempdir().unwrap();
    let _old = Identity::load_or_create(dst.path()).unwrap();
    stage_import(dst.path(), &file, PASS).unwrap();
    let pending = dst.path().join(PENDING_DIR);
    // Arrêt brutal juste après l'étape « amis » : la base est en place, l'identité pas encore.
    std::fs::copy(pending.join(DB_FILE), dst.path().join(DB_FILE)).unwrap();
    assert!(apply_pending_import(dst.path(), None).unwrap());
    assert_eq!(Identity::load_or_create(dst.path()).unwrap().public_key_hex(), id.public_key_hex());
    assert_eq!(FriendsDb::open(dst.path().join(DB_FILE)).unwrap().list_friends().unwrap().len(), 2);
    // Rejouée en entier : sans rien de nouveau à faire (pas de pending), toujours sans effet.
    assert!(!apply_pending_import(dst.path(), None).unwrap());
}

#[test]
fn apply_failure_rolls_back_and_keeps_the_restore_for_the_next_launch() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);
    let dst = tempfile::tempdir().unwrap();
    let (old_id, old_db) = setup(dst.path());
    old_db
        .add_friend(&Friend { public_key: key('d'), name: "Dora".into(), trust: TrustLevel::Ask, added_at: 1 })
        .unwrap();
    drop(old_db);
    stage_import(dst.path(), &file, PASS).unwrap();
    // Panne à l'étape « identité » : un dossier occupe le nom du fichier .bak voulu (équivalent d'un fichier verrouillé).
    let pending_stamp = std::fs::read_to_string(dst.path().join(PENDING_DIR).join(STAMP_FILE)).unwrap();
    let obstacle = dst.path().join(format!("identity.key.bak-{}", pending_stamp.trim()));
    std::fs::create_dir_all(&obstacle).unwrap();
    let none = std::time::Duration::ZERO;
    assert!(apply_pending_import_with(dst.path(), None, 2, none).is_err());
    // Erreur d'E/S : la restauration n'est pas perdue, elle est rejouée au démarrage suivant.
    assert!(has_pending_import(dst.path()));
    assert_eq!(Identity::load_or_create(dst.path()).unwrap().public_key_hex(), old_id.public_key_hex());
    let friends = FriendsDb::open(dst.path().join(DB_FILE)).unwrap().list_friends().unwrap();
    assert!(friends.iter().any(|f| f.name == "Dora"), "{friends:?}");
    // Le verrou disparaît : le démarrage suivant applique la restauration.
    std::fs::remove_dir_all(&obstacle).unwrap();
    assert!(apply_pending_import_with(dst.path(), None, 0, none).unwrap());
    assert!(!dst.path().join(PENDING_DIR).exists());
    assert_eq!(Identity::load_or_create(dst.path()).unwrap().public_key_hex(), id.public_key_hex());
}

#[test]
fn apply_gives_up_after_too_many_failed_launches() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);
    let dst = tempfile::tempdir().unwrap();
    let (old_id, old_db) = setup(dst.path());
    drop(old_db);
    stage_import(dst.path(), &file, PASS).unwrap();
    let stamp = std::fs::read_to_string(dst.path().join(PENDING_DIR).join(STAMP_FILE)).unwrap();
    std::fs::create_dir_all(dst.path().join(format!("identity.key.bak-{}", stamp.trim()))).unwrap();
    let none = std::time::Duration::ZERO;
    for _ in 0..MAX_APPLY_LAUNCHES - 1 {
        assert!(apply_pending_import_with(dst.path(), None, 0, none).is_err());
        assert!(has_pending_import(dst.path()));
    }
    assert!(apply_pending_import_with(dst.path(), None, 0, none).is_err());
    assert!(!dst.path().join(PENDING_DIR).exists());
    assert_eq!(Identity::load_or_create(dst.path()).unwrap().public_key_hex(), old_id.public_key_hex());
}

#[test]
fn hearth_groups_are_set_aside_when_the_key_changes() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);
    let dst = tempfile::tempdir().unwrap();
    let _old = Identity::load_or_create(dst.path()).unwrap();
    let hearth = dst.path().join("hearth-test");
    std::fs::create_dir_all(&hearth).unwrap();
    std::fs::write(hearth.join("meta.json"), b"{}").unwrap();
    stage_import(dst.path(), &file, PASS).unwrap();
    assert!(apply_pending_import(dst.path(), Some(&hearth)).unwrap());
    assert!(!hearth.exists());
    let stamp_bak = std::fs::read_dir(dst.path()).unwrap().filter_map(|e| e.ok()).any(|e| {
        e.file_name().to_string_lossy().starts_with("hearth-test.bak-") && e.path().join("meta.json").is_file()
    });
    assert!(stamp_bak);
}

#[test]
fn hearth_groups_are_kept_when_the_key_is_unchanged() {
    let src = tempfile::tempdir().unwrap();
    let (id, db) = setup(src.path());
    let file = export(src.path(), &id, &db, PASS);
    // Restaurer sur place : la connexion de l'application est fermée (elle l'est avant le redémarrage).
    drop(db);
    let hearth = src.path().join("hearth-test");
    std::fs::create_dir_all(&hearth).unwrap();
    stage_import(src.path(), &file, PASS).unwrap();
    assert!(apply_pending_import(src.path(), Some(&hearth)).unwrap());
    assert!(hearth.exists());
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

#[test]
fn payload_debug_hides_secret() {
    let p =
        BackupPayload { identity_key: hex::encode([5u8; 32]), public_key: key('1'), created_at: 0, friends_db: None };
    assert!(!format!("{p:?}").contains(&hex::encode([5u8; 32])));
}
