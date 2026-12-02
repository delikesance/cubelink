//! Paramètres rapides et fabriques communes aux tests de sauvegarde.

use std::path::{Path, PathBuf};

use core_lib::types::{Friend, TrustLevel};

use crate::friends_db::FriendsDb;
use crate::identity::Identity;
use crate::identity_backup::export::export_identity_with;
use crate::identity_backup::KdfParams;

/// Coût réduit : les tests vérifient la logique, pas la dureté d'Argon2.
pub(super) const FAST: KdfParams = KdfParams { m_cost_kib: 64, t_cost: 1, parallelism: 1 };
pub(super) const PASS: &str = "correct cheval pile";

pub(super) fn key(c: char) -> String {
    c.to_string().repeat(64)
}

pub(super) fn setup(dir: &Path) -> (Identity, FriendsDb) {
    let id = Identity::load_or_create(dir).unwrap();
    let db = FriendsDb::open(dir.join("friends.db")).unwrap();
    db.add_friend(&Friend { public_key: key('a'), name: "Alice".into(), trust: TrustLevel::Always, added_at: 42 })
        .unwrap();
    db.add_friend(&Friend { public_key: key('b'), name: "Bob é".into(), trust: TrustLevel::Ask, added_at: 43 })
        .unwrap();
    (id, db)
}

pub(super) fn export(dir: &Path, id: &Identity, db: &FriendsDb, pass: &str) -> PathBuf {
    let out = dir.join("moi.cubelink-id");
    export_identity_with(id, db, dir, pass, &out, FAST).unwrap();
    out
}
