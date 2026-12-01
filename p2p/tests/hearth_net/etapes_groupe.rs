//! Étapes du scénario autour du groupe : refus, invitation, rattrapage, bail, gouvernance, longue chaîne.

use crate::scenario::Ctx;
use crate::support::*;
use p2p_lib::hearth::lease::{Claim, ClaimReply, ConflictKind, Lease, ReleaseReason};
use p2p_lib::hearth::model::{GroupId, GroupOp, Proposal, Sig, SignedOp};
use p2p_lib::hearth::proto::{HearthConn, NetError};
use p2p_lib::hearth::store::GroupKey;
use p2p_lib::hearth::version::SignedVersion;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Un non-membre est refusé sans un octet de réponse, partout.
pub(crate) async fn refus_du_non_membre(cx: &Ctx) {
    let (a, c) = (&cx.a, &cx.c);
    let g1 = cx.g1;
    // Un non-membre est refusé sans un octet de réponse, partout.
    {
        let conn = HearthConn::connect(&c.ep, a.addr()).await.unwrap();
        assert_eq!(conn.hello(&g1, 0, &[]).await.unwrap_err(), NetError::NoReply);
    }
    {
        let conn = HearthConn::connect(&c.ep, a.addr()).await.unwrap();
        assert_eq!(conn.get_ops(&g1, 0).await.unwrap_err(), NetError::NoReply);
    }
    {
        // Un groupe inconnu se comporte exactement comme un groupe où l'on n'est pas membre.
        let conn = HearthConn::connect(&c.ep, a.addr()).await.unwrap();
        assert_eq!(conn.hello(&GroupId::random(), 0, &[]).await.unwrap_err(), NetError::NoReply);
    }
    {
        let conn = HearthConn::connect(&c.ep, a.addr()).await.unwrap();
        let lease = Lease::new(g1, c.key, None);
        assert_eq!(conn.send_lease(&lease).await.unwrap_err(), NetError::NoReply);
    }
    // Un ami qui n'est pas ami de A ne peut pas inviter A.
    {
        let stranger = node(false).await;
        let conn = HearthConn::connect(&stranger.ep, a.addr()).await.unwrap();
        let g = GroupId::random();
        let op = SignedOp::create(&*stranger.ident, g, "Intrus", pack(), &BTreeSet::from([a.key])).unwrap();
        assert_eq!(conn.send_invite(&[op], &GroupKey::random()).await.unwrap_err(), NetError::NoReply);
        assert!(a.delegate.invites.lock().unwrap().is_empty());
    }
}

/// Invitation de B par A (amis) : la chaîne est rejouée, la clé de groupe arrive.
pub(crate) async fn invitation_de_b(cx: &Ctx) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    let key1 = cx.key1.clone();
    // Invitation de B par A (A et B sont amis) : la chaîne est rejouée, la clé de groupe arrive.
    {
        let conn = HearthConn::connect(&a.ep, b.addr()).await.unwrap();
        let ops = a.with_group(&g1, |g| g.ops().to_vec());
        conn.send_invite(&ops, &key1).await.unwrap();
    }
    assert_eq!(b.delegate.invites.lock().unwrap().as_slice(), &[(a.key, g1)]);
    assert_eq!(b.with_group(&g1, |g| g.state().clone()), a.with_group(&g1, |g| g.state().clone()));
    assert_eq!(b.with_group(&g1, |g| g.key().clone()), key1);
    // Relecture du disque de B : tout se revalide.
    let reopened = b.delegate.store.open_group(&g1).unwrap();
    assert_eq!(reopened.state().op_seq, 1);
}

/// Rattrapage : A fait évoluer le groupe, B rattrape.
pub(crate) async fn rattrapage_des_operations(cx: &Ctx) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    // Rattrapage : A fait évoluer le groupe, B rattrape.
    {
        let mut newer = pack();
        newer.minecraft = "1.21.4".into();
        let op = a.with_group(&g1, |g| g.state().sign_single(GroupOp::PackUpdate { pack: newer }, &*a.ident)).unwrap();
        a.with_group(&g1, |g| g.append_op(&op)).unwrap();
        assert_eq!(b.with_group(&g1, |g| g.state().op_seq), 1);
        catch_up(b, &g1, &a.addr()).await;
        assert_eq!(b.with_group(&g1, |g| g.state().clone()), a.with_group(&g1, |g| g.state().clone()));
    }
}

/// Bail signé, première phase : prise en deux phases (claim acquitté, second claim en conflit), claims rejetés.
/// Rend la connexion d'A vers B, celle de B vers A et le dernier claim acquitté.
pub(crate) async fn bail_claims(cx: &Ctx, v2: &SignedVersion) -> (HearthConn, HearthConn, Claim) {
    let (a, b, c) = (&cx.a, &cx.b, &cx.c);
    let g1 = cx.g1;
    let conn = HearthConn::connect(&a.ep, b.addr()).await.unwrap();
    // Première phase : B garde le premier claim comme verrou ; une autre partie du même titulaire est en conflit.
    let draft = Lease::new(g1, a.key, Some((v2.id(), 2)));
    let claim = Claim::of(&draft);
    assert_eq!(conn.claim_lease(&claim).await.unwrap(), ClaimReply::Ack);
    let rival = Claim::of(&Lease::new(g1, a.key, Some((v2.id(), 2))));
    let ClaimReply::Conflict(conf) = conn.claim_lease(&rival).await.unwrap() else { panic!("conflit attendu") };
    assert_eq!((conf.kind, conf.holder, conf.lease_id), (ConflictKind::Claim, a.key, claim.lease_id));
    // Un claim au nom d'un autre, ou d'une autre époque, est rejeté ; un non-membre n'a pas de réponse.
    let cb = HearthConn::connect(&b.ep, a.addr()).await.unwrap();
    assert!(matches!(cb.claim_lease(&claim).await, Err(NetError::Rejected(_))));
    let mut old_epoch = claim.clone();
    old_epoch.epoch = 3;
    assert!(matches!(conn.claim_lease(&old_epoch).await, Err(NetError::Rejected(_))));
    let cc = HearthConn::connect(&c.ep, a.addr()).await.unwrap();
    assert_eq!(cc.claim_lease(&claim).await.unwrap_err(), NetError::NoReply);
    // Le candidat qui renonce relâche son verrou (release avec seq 0) : le claim suivant est acquitté.
    conn.release_lease(&g1, claim.lease_id, 0, ReleaseReason::Handover, None).await.unwrap();
    let again = Claim::of(&Lease::new(g1, a.key, Some((v2.id(), 2))));
    assert_eq!(conn.claim_lease(&again).await.unwrap(), ClaimReply::Ack);
    (conn, cb, again)
}

/// Bail signé, seconde phase : annoncé à B, valable 90 s depuis la réception, expiré ensuite ; relâché à la fin de partie
/// avec une pierre tombale.
pub(crate) async fn bail_signe(cx: &Ctx, v2: &SignedVersion) -> (HearthConn, HearthConn, Lease) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    let (conn, cb, again) = bail_claims(cx, v2).await;
    let lease = Lease::new(g1, a.key, Some((v2.id(), 2))).with_lease_id(again.lease_id).signed(&*a.ident);
    conn.send_lease(&lease).await.unwrap();
    let now = Instant::now();
    {
        let table = b.delegate.leases.lock().unwrap();
        assert_eq!(table.holder(&g1, now).map(|l| l.holder), Some(a.key));
        assert!(table.locked_claim(&g1, now).is_none(), "le premier bail remplace le verrou");
        assert!(table.holder(&g1, now + Duration::from_secs(89)).is_some());
        assert!(table.holder(&g1, now + Duration::from_secs(91)).is_none(), "bail expiré");
        assert_eq!(table.unclean(&g1, now + Duration::from_secs(91)).len(), 1, "partie mal terminée");
    }
    // Le bail est visible dans l'état renvoyé par `Hello`, toujours signé.
    let status = HearthConn::connect(&a.ep, b.addr()).await.unwrap().hello(&g1, 3, &[]).await.unwrap();
    let seen = status.lease.expect("bail relayé");
    assert!(seen.verify());
    assert_eq!(seen.holder, a.key);
    (conn, cb, lease)
}

/// Bail signé, fin : un bail falsifié ou d'une autre époque est rejeté ; fin de partie, pierre tombale, renouvellement
/// tardif ignoré.
pub(crate) async fn bail_falsifie_et_relache(
    cx: &Ctx,
    v2: &SignedVersion,
    conn: &HearthConn,
    cb: &HearthConn,
    lease: &Lease,
) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    // Un bail annoncé au nom d'un autre membre est rejeté ; un bail falsifié ou d'une autre époque aussi.
    let forged = Lease::new(g1, a.key, None).signed(&*a.ident);
    assert!(matches!(cb.send_lease(&forged).await, Err(NetError::Rejected(_))));
    let mut tampered = lease.renewed().signed(&*a.ident);
    tampered.seq += 5;
    assert!(matches!(conn.send_lease(&tampered).await, Err(NetError::Rejected(_))));
    let stale_epoch = lease.renewed().at_epoch(2).signed(&*a.ident);
    assert!(matches!(conn.send_lease(&stale_epoch).await, Err(NetError::Rejected(_))));
    let unsigned = Lease::new(g1, a.key, None);
    assert!(matches!(conn.send_lease(&unsigned).await, Err(NetError::Rejected(_))));
    // Fin de partie : pierre tombale, un renouvellement tardif de la même partie est ignoré.
    conn.release_lease(&g1, lease.lease_id, lease.seq, ReleaseReason::Stopped, Some(v2.id())).await.unwrap();
    assert!(b.delegate.leases.lock().unwrap().holder(&g1, Instant::now()).is_none());
    let late: Lease = lease.renewed().signed(&*a.ident);
    conn.send_lease(&late).await.unwrap();
    assert!(b.delegate.leases.lock().unwrap().holder(&g1, Instant::now()).is_none(), "bail relâché : pierre tombale");
}

/// Gouvernance asynchrone : B propose, vote ; A vote à son tour et finalise.
pub(crate) async fn gouvernance_asynchrone(cx: &Ctx) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    // Gouvernance asynchrone : B propose, vote ; A vote à son tour et finalise.
    {
        let d = node(false).await;
        let prop = b.with_group(&g1, |g| {
            let mut p = Proposal::new(g.state(), GroupOp::AddMember { key: d.key }).unwrap();
            p.vote(g.state(), &*b.ident).unwrap();
            p
        });
        let conn = HearthConn::connect(&b.ep, a.addr()).await.unwrap();
        conn.propose(&g1, &prop).await.unwrap();
        assert_eq!(a.with_group(&g1, |g| g.proposals().count()), 1);
        // Une signature qui n'est pas celle du votant, ou une proposition inconnue : rejetées.
        assert!(matches!(conn.vote(&g1, prop.id(), Sig([0; 64])).await, Err(NetError::Rejected(_))));
        assert!(matches!(conn.vote(&g1, [3; 32], prop.sign(&*b.ident)).await, Err(NetError::Rejected(_))));
        conn.vote(&g1, prop.id(), prop.sign(&*b.ident)).await.unwrap();
        // Sous gouvernance « créateur », la signature de A est nécessaire.
        let status = a.with_group(&g1, |g| g.add_vote(&prop.id(), a.key, prop.sign(&*a.ident))).unwrap();
        assert!(status.ready, "{status:?}");
        let op = a.with_group(&g1, |g| g.finalize(&prop.id())).unwrap();
        assert!(matches!(op.op, GroupOp::AddMember { .. }));
        assert_eq!(a.with_group(&g1, |g| g.proposals().count()), 0);
    }
    catch_up(b, &g1, &a.addr()).await;
}

/// Longue chaîne : l'invitation porte un préfixe, C rattrape le reste auprès de A avant d'accepter.
pub(crate) async fn longue_chaine(cx: &Ctx, v3: &SignedVersion) {
    let (a, b, c) = (&cx.a, &cx.b, &cx.c);
    let g1 = cx.g1;
    let key1 = cx.key1.clone();
    // Longue chaîne : A ajoute C à G1 puis enchaîne assez d'opérations pour dépasser 64 Kio. L'invitation porte un
    // préfixe, C rattrape le reste auprès de A avant d'accepter.
    {
        let add_c = a.with_group(&g1, |g| g.state().sign_single(GroupOp::AddMember { key: c.key }, &*a.ident)).unwrap();
        a.with_group(&g1, |g| g.append_op(&add_c)).unwrap();
        for i in 0..160 {
            let mut p = pack();
            p.minecraft = format!("1.21.{}", 10 + i);
            let op = a.with_group(&g1, |g| g.state().sign_single(GroupOp::PackUpdate { pack: p }, &*a.ident)).unwrap();
            a.with_group(&g1, |g| g.append_op(&op)).unwrap();
        }
        let ops = a.with_group(&g1, |g| g.ops().to_vec());
        let size: usize = ops.iter().map(|o| serde_json::to_vec(o).unwrap().len()).sum();
        assert!(size > 64 * 1024, "la chaîne ne tient pas dans un message ({size} octets)");
        let conn = HearthConn::connect(&a.ep, c.addr()).await.unwrap();
        conn.send_invite(&ops, &key1).await.unwrap();
        assert_eq!(c.with_group(&g1, |g| g.state().op_seq), ops.len() as u64);
        assert_eq!(c.with_group(&g1, |g| g.state().clone()), a.with_group(&g1, |g| g.state().clone()));
        assert_eq!(c.with_group(&g1, |g| g.key().clone()), key1);
        // C est maintenant membre : il rattrape les en-têtes, et B apprend aussi les nouvelles opérations.
        catch_up(c, &g1, &a.addr()).await;
        catch_up(b, &g1, &a.addr()).await;
        assert_eq!(b.with_group(&g1, |g| g.state().op_seq), ops.len() as u64);
        assert_eq!(c.with_group(&g1, |g| g.heads()), vec![v3.id()]);
    }
}
