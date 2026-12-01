//! Application de l'import au démarrage : sauvegardes `.bak`, reprise, retour arrière et groupes Hearth.

use core_lib::types::{Friend, TrustLevel};

use super::support::{export, key, setup, PASS};
use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::identity_backup::apply::{
    apply_pending_import, apply_pending_import_with, open_db_files, MAX_APPLY_LAUNCHES,
};
use crate::identity_backup::stage::{has_pending_import, stage_import};
use crate::identity_backup::{DB_FILE, PENDING_DIR, STAMP_FILE};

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
