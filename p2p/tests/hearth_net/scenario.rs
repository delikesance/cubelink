//! Scénario : non-membre refusé, création de groupe, invitation, rattrapage des opérations, publication d'un monde,
//! rapatriement et matérialisation, deuxième version, bail, gouvernance, file d'envoi, accès aux blobs, longue chaîne.
//! Les étapes vivent dans `etapes_groupe` et `etapes_monde`.

use crate::etapes_groupe::*;
use crate::etapes_monde::*;
use crate::support::*;
use p2p_lib::hearth::model::{GroupId, SignedOp};
use p2p_lib::hearth::store::GroupKey;
use p2p_lib::hearth::sync::FetchOptions;
use std::collections::BTreeSet;
use std::time::Duration;

/// Les quatre nœuds, le groupe G1 = {A, B} créé par A (C n'en est pas membre) et les options de rapatriement.
pub(crate) struct Ctx {
    pub(crate) a: Node,
    pub(crate) b: Node,
    pub(crate) c: Node,
    /// E ne sert pas les blobs : sert à tester la bascule de pair.
    pub(crate) e: Node,
    pub(crate) wait: FetchOptions,
    pub(crate) g1: GroupId,
    pub(crate) key1: GroupKey,
}

impl Ctx {
    pub(crate) async fn new() -> Ctx {
        let (a, b, c) = (node(true).await, node(true).await, node(true).await);
        // E ne sert pas les blobs : sert à tester la bascule de pair.
        let e = node(false).await;
        a.befriend(&b);
        b.befriend(&a);
        a.befriend(&c);
        c.befriend(&a);
        c.befriend(&b);
        b.befriend(&c);
        let wait = FetchOptions::default();
        // Création de A : groupe G1 = {A, B}. C n'en est pas membre.
        let g1 = GroupId::random();
        let key1 = GroupKey::random();
        let create = SignedOp::create(&*a.ident, g1, "Les copains", pack(), &BTreeSet::from([b.key])).unwrap();
        let group = a.delegate.store.create(&create, key1.clone()).unwrap();
        a.delegate.groups.lock().unwrap().insert(g1, group);
        assert!(a.group_dir(&g1).join("ops.jsonl").is_file());
        Ctx { a, b, c, e, wait, g1, key1 }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hearth_over_real_endpoints() {
    tokio::time::timeout(Duration::from_secs(180), scenario())
        .await
        .expect("le scénario ne doit pas dépasser 3 minutes");
}

async fn scenario() {
    let cx = Ctx::new().await;
    refus_du_non_membre(&cx).await;
    invitation_de_b(&cx).await;
    rattrapage_des_operations(&cx).await;
    let (world_a, p1, v1, dest_b) = publier_et_rapatrier_un_monde(&cx).await;
    let v2 = deuxieme_version(&cx, &world_a, &p1, &v1, &dest_b).await;
    let (conn, cb, lease) = bail_signe(&cx, &v2).await;
    bail_falsifie_et_relache(&cx, &v2, &conn, &cb, &lease).await;
    gouvernance_asynchrone(&cx).await;
    let (p3, v3) = file_d_envoi(&cx, &world_a, &v2).await;
    controle_d_acces_des_blobs(&cx, &p1).await;
    longue_chaine(&cx, &v3).await;
    bascule_de_pair(&cx, &p3, &world_a).await;
    liberation(&cx, &p1).await;
}
