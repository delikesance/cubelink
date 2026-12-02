//! Étapes du scénario autour du monde : publication, versions, file d'envoi, accès aux blobs, bascule de pair.

use crate::scenario::Ctx;
use crate::support::*;
use p2p_lib::hearth::model::{GroupId, SignedOp};
use p2p_lib::hearth::outbox::{MemberReplica, Outbox, Replica};
use p2p_lib::hearth::store::GroupKey;
use p2p_lib::hearth::sync::{FetchOptions, PublishedWorld, SyncError};
use p2p_lib::hearth::version::{SignedVersion, VersionKind};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Publication d'un vrai monde chez A, puis rapatriement par B. Rend le dossier du monde, sa publication, la version 1 et la destination chez B.
pub(crate) async fn publier_et_rapatrier_un_monde(
    cx: &Ctx,
) -> (tempfile::TempDir, PublishedWorld, SignedVersion, PathBuf) {
    let (a, b, wait) = (&cx.a, &cx.b, &cx.wait);
    let g1 = cx.g1;
    // Publication d'un vrai monde chez A, puis rapatriement par B.
    let world_a = tempfile::tempdir().unwrap();
    write_world(world_a.path());
    // Les fichiers « calmes » (plus de 2 s) seront mémorisés : la republication ne les relira pas.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let p1 = a.world.publish_dir(&g1, world_a.path()).await.unwrap();
    assert_eq!(p1.files, 5, "session.lock et *.tmp exclus");
    assert_eq!(p1.imported, 5);
    let expected_total = (2_000 + 3 * MIB + 4 * MIB + 2 * MIB + 17 + 900) as u64;
    assert_eq!(p1.total_size, expected_total);
    let v1 = version(&a.ident, g1, 1, None, p1.collection, p1.total_size, VersionKind::Session);
    a.with_group(&g1, |g| g.add_version(v1.clone())).unwrap();
    a.mark_complete(v1.id());

    catch_up(b, &g1, &a.addr()).await;
    assert_eq!(b.with_group(&g1, |g| g.heads()), vec![v1.id()]);
    let r1 = b.world.fetch(&b.ep, &g1, &[a.addr()], &p1.collection, p1.total_size, wait).await.unwrap();
    assert_eq!((r1.files, r1.missing_files), (5, 5));
    assert!(r1.downloaded_bytes >= expected_total, "tout a voyagé : {} octets", r1.downloaded_bytes);
    assert_eq!(r1.total_size, expected_total);
    b.mark_complete(v1.id());
    assert!(b.world.is_complete(&p1.collection).await);

    let dest_b = b._dir.path().join("hearth-world").join("world");
    assert_eq!(b.world.materialize(&p1.collection, &dest_b).await.unwrap(), 5);
    assert_eq!(tree(&dest_b), tree(world_a.path()), "octets identiques après matérialisation");
    assert_eq!(tree(&dest_b).len(), 5);
    assert!(!dest_b.join("session.lock").exists());
    (world_a, p1, v1, dest_b)
}

/// Deuxième version : un seul fichier change, seul ce blob voyage. Rend la version 2.
pub(crate) async fn deuxieme_version(
    cx: &Ctx,
    world_a: &tempfile::TempDir,
    p1: &PublishedWorld,
    v1: &SignedVersion,
    dest_b: &Path,
) -> SignedVersion {
    let (a, b, wait) = (&cx.a, &cx.b, &cx.wait);
    let g1 = cx.g1;
    // Deuxième version : un seul fichier change, seul ce blob voyage.
    let changed = world_a.path().join("region/r.0.1.mca");
    let mut bytes = std::fs::read(&changed).unwrap();
    for b in bytes.iter_mut().skip(1_000_000).take(64) {
        *b ^= 0xFF;
    }
    std::fs::write(&changed, &bytes).unwrap();
    let p2 = a.world.publish_dir(&g1, world_a.path()).await.unwrap();
    assert_ne!(p2.collection, p1.collection);
    assert_eq!(p2.imported, 1, "les quatre autres fichiers n'ont pas été relus");
    assert_eq!(p2.total_size, p1.total_size);
    let v2 = version(&a.ident, g1, 2, Some(v1.id()), p2.collection, p2.total_size, VersionKind::Checkpoint);
    a.with_group(&g1, |g| g.add_version(v2.clone())).unwrap();
    a.mark_complete(v2.id());
    catch_up(b, &g1, &a.addr()).await;
    assert_eq!(b.with_group(&g1, |g| g.heads()), vec![v2.id()]);
    let r2 = b.world.fetch(&b.ep, &g1, &[a.addr()], &p2.collection, p2.total_size, wait).await.unwrap();
    assert_eq!(r2.missing_files, 1, "un seul fichier manquait");
    let changed_len = (4 * MIB) as u64;
    assert!(r2.downloaded_bytes >= changed_len, "le fichier modifié a voyagé : {}", r2.downloaded_bytes);
    assert!(
        r2.downloaded_bytes < changed_len + 64 * 1024,
        "seul le blob modifié voyage : {} octets reçus pour {} de monde",
        r2.downloaded_bytes,
        p2.total_size
    );
    b.mark_complete(v2.id());
    // Le monde matérialisé est remplacé en bloc, sans résidu.
    assert_eq!(b.world.materialize(&p2.collection, dest_b).await.unwrap(), 5);
    assert_eq!(tree(dest_b), tree(world_a.path()));
    let siblings: Vec<String> = std::fs::read_dir(dest_b.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(siblings, vec!["world".to_string()], "aucun dossier temporaire ne traîne");
    v2
}

/// File d'envoi : version 3 (point de reprise) en file chez A, puis livrée à B. Rend la publication et la version 3.
pub(crate) async fn file_d_envoi(
    cx: &Ctx,
    world_a: &tempfile::TempDir,
    v2: &SignedVersion,
) -> (PublishedWorld, SignedVersion) {
    let (a, b) = (&cx.a, &cx.b);
    let g1 = cx.g1;
    // File d'envoi : version 3 (point de reprise) en file chez A.
    std::fs::write(world_a.path().join("level.dat"), noise(77, 2_500)).unwrap();
    let p3 = a.world.publish_dir(&g1, world_a.path()).await.unwrap();
    let v3 = version(&a.ident, g1, 3, Some(v2.id()), p3.collection, p3.total_size, VersionKind::Checkpoint);
    a.with_group(&g1, |g| g.add_version(v3.clone())).unwrap();
    let outbox_dir = a.with_group(&g1, |g| g.outbox_dir());
    let outbox = Arc::new(Outbox::open(&outbox_dir).unwrap());
    assert!(outbox.enqueue(v3.clone()).unwrap());

    let member_b: Arc<dyn Replica> = Arc::new(
        MemberReplica::new(a.ep.clone(), b.addr(), BTreeSet::from([g1])).with_confirm_timeout(Duration::from_secs(60)),
    );
    // a) Aucun membre joignable : l'entrée reste en file, sur le disque.
    let r = outbox.drain(&[]).await;
    assert_eq!((r.delivered.len(), r.pending), (0, 1));
    drop(outbox);
    let outbox = Arc::new(Outbox::open(&outbox_dir).unwrap());
    assert_eq!(outbox.len(), 1, "la file survit au redémarrage");
    // b) Le membre est joignable mais refuse : l'entrée reste, l'échec est noté.
    b.delegate.refuse_offers.store(true, Ordering::SeqCst);
    let r = outbox.drain(std::slice::from_ref(&member_b)).await;
    assert_eq!((r.delivered.len(), r.pending, r.failures.len()), (0, 1, 1));
    assert!(r.failures[0].2.contains("pas maintenant"), "{:?}", r.failures);
    assert_eq!(outbox.pending()[0].attempts, 1);
    // c) Il apparaît (boucle d'envoi) : il rapatrie la version, l'entrée est livrée puis retirée.
    b.delegate.refuse_offers.store(false, Ordering::SeqCst);
    let online = Arc::new(AtomicBool::new(false));
    let (flag, replica) = (online.clone(), member_b.clone());
    let task = outbox.spawn_drain_loop(
        Arc::new(move || if flag.load(Ordering::SeqCst) { vec![replica.clone()] } else { Vec::new() }),
        Duration::from_millis(200),
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(outbox.len(), 1);
    online.store(true, Ordering::SeqCst);
    outbox.wake();
    eventually("l'entrée est livrée", || outbox.is_empty()).await;
    task.stop().await;
    assert!(b.delegate.complete.lock().unwrap().contains(&v3.id()), "B a tout le contenu de la version 3");
    assert!(b.world.is_complete(&p3.collection).await);
    assert_eq!(b.with_group(&g1, |g| g.heads()), vec![v3.id()]);
    let dest_b3 = b._dir.path().join("hearth-world").join("world3");
    b.world.materialize(&p3.collection, &dest_b3).await.unwrap();
    assert_eq!(tree(&dest_b3), tree(world_a.path()));
    (p3, v3)
}

/// Contrôle d'accès des blobs : par groupe et par racine.
pub(crate) async fn controle_d_acces_des_blobs(cx: &Ctx, p1: &PublishedWorld) {
    let (a, c, wait) = (&cx.a, &cx.c, &cx.wait);
    let g1 = cx.g1;
    // Contrôle d'accès des blobs : par groupe et par racine.
    // C n'est membre d'aucun groupe de A : connexion refusée, rien ne sort.
    let err = c.world.fetch(&c.ep, &g1, &[a.addr()], &p1.collection, p1.total_size, wait).await.unwrap_err();
    assert!(matches!(err, SyncError::Net(_)), "{err}");
    assert!(!c.world.is_complete(&p1.collection).await);
    // G2 = {A, C} avec son propre monde : C lit G2 mais pas G1, bien qu'il soit membre « de quelque chose » chez A.
    let g2 = GroupId::random();
    let create2 = SignedOp::create(&*a.ident, g2, "Autre groupe", pack(), &BTreeSet::from([c.key])).unwrap();
    let grp2 = a.delegate.store.create(&create2, GroupKey::random()).unwrap();
    a.delegate.groups.lock().unwrap().insert(g2, grp2);
    let tiny = tempfile::tempdir().unwrap();
    std::fs::write(tiny.path().join("level.dat"), noise(9, 3_000)).unwrap();
    let q = a.world.publish_dir(&g2, tiny.path()).await.unwrap();
    let rc = c.world.fetch(&c.ep, &g2, &[a.addr()], &q.collection, q.total_size, wait).await.unwrap();
    assert_eq!(rc.files, 1);
    // C se fait passer pour le groupe G2 en demandant la collection de G1 : la requête est refusée (c'est la
    // racine demandée qui est contrôlée, pas le groupe annoncé par le client).
    let err = c.world.fetch(&c.ep, &g2, &[a.addr()], &p1.collection, p1.total_size, wait).await.unwrap_err();
    assert!(matches!(err, SyncError::Net(_)), "{err}");
    assert!(!c.world.is_complete(&p1.collection).await);
}

/// Rapatriement avec bascule de pair : E ne sert pas les blobs, B oui. C reçoit la version 3 de B.
pub(crate) async fn bascule_de_pair(cx: &Ctx, p3: &PublishedWorld, world_a: &tempfile::TempDir) {
    let (b, c, e, wait) = (&cx.b, &cx.c, &cx.e, &cx.wait);
    let g1 = cx.g1;
    // Rapatriement avec bascule de pair : E ne sert pas les blobs, B oui. C reçoit la version 3 de B.
    let r = c.world.fetch(&c.ep, &g1, &[e.addr(), b.addr()], &p3.collection, p3.total_size, wait).await.unwrap();
    assert_eq!(r.missing_files, 5);
    let dest_c = c._dir.path().join("world");
    c.world.materialize(&p3.collection, &dest_c).await.unwrap();
    assert_eq!(tree(&dest_c), tree(world_a.path()));
    // Une taille signée différente de la réalité est refusée (monde qui ment).
    let liar = c.world.fetch(&c.ep, &g1, &[b.addr()], &p3.collection, p3.total_size + 1, wait).await;
    assert!(matches!(liar, Err(SyncError::SizeMismatch { .. })), "{liar:?}");
    // Et un plafond de taille trop bas arrête tout avant le moindre transfert.
    let capped = FetchOptions { max_total: 1000, ..FetchOptions::default() };
    assert!(matches!(
        c.world.fetch(&c.ep, &g1, &[b.addr()], &p3.collection, p3.total_size, &capped).await,
        Err(SyncError::TooLarge(_))
    ));
    // Une croissance démesurée par rapport à la version précédente et un disque trop plein arrêtent aussi tout avant le
    // moindre transfert (une grande taille signée ne coûte rien à l'émetteur).
    let grown = FetchOptions { previous_total: Some(0), ..FetchOptions::default() };
    let huge = 3 * 1024 * 1024 * 1024u64;
    assert!(matches!(
        c.world.fetch(&c.ep, &g1, &[b.addr()], &p3.collection, huge, &grown).await,
        Err(SyncError::Oversize { .. })
    ));
    let full = FetchOptions { free_bytes: Some(1024), confirmed: true, ..FetchOptions::default() };
    assert!(matches!(
        c.world.fetch(&c.ep, &g1, &[b.addr()], &p3.collection, p3.total_size, &full).await,
        Err(SyncError::NoSpace { .. })
    ));
}

/// Libération : une collection relâchée n'est plus servie.
pub(crate) async fn liberation(cx: &Ctx, p1: &PublishedWorld) {
    let (a, c, wait) = (&cx.a, &cx.c, &cx.wait);
    let g1 = cx.g1;
    // Libération : une collection relâchée n'est plus servie (C, qui ne l'a pas, ne peut plus la rapatrier).
    a.world.release(&g1, &p1.collection).await.unwrap();
    let err = c.world.fetch(&c.ep, &g1, &[a.addr()], &p1.collection, p1.total_size, wait).await.unwrap_err();
    assert!(matches!(err, SyncError::Net(_)), "{err}");
}
