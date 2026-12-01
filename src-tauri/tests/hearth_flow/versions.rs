//! #96 et #99 : vieilles versions libérées, restauration, file d'envoi.

use crate::common::wait_for;
use crate::support::*;
use cubelink_app::hearth::LeaveError;
use p2p_lib::hearth::version::VersionKind;
use std::path::Path;
use std::time::Duration;

/// Un monde d'environ `len` octets, distinct selon `seed`.
pub(crate) fn big_world(dir: &Path, seed: u8, len: usize) {
    std::fs::create_dir_all(dir).unwrap();
    let data: Vec<u8> =
        (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed).wrapping_add((i >> 8) as u8)).collect();
    std::fs::write(dir.join("region.mca"), data).unwrap();
}

/// Alice publie quatre versions, Bob (qui ne fait que rejoindre) les reçoit toutes. Sa synchro libère toute seule les
/// vieilles (date de réception ici, pas `created_at`), la page du serveur mesure les blobs, « Restaurer » n'est proposé
/// que pour les mondes présents.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn un_membre_qui_ne_fait_que_rejoindre_libere_les_vieilles_versions() {
    let (peers, g, _id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    let mut vs = Vec::new();
    for n in 1..=3u8 {
        let d = a.dir.path().join(format!("monde-{n}"));
        big_world(&d, n, 60_000);
        let parent = vs.last().map(|v: &p2p_lib::hearth::version::SignedVersion| (v.id(), v.header.number));
        let v = a.rt().publish_version(g, &d, VersionKind::Session, parent, 60).await.unwrap();
        wait_for("monde complet chez Bob", 40, || {
            b.rt().head(&g).is_some_and(|h| h.id() == v.id() && b.rt().world_complete(&h))
        })
        .await;
        vs.push(v);
    }
    let (v1, v2, v3) = (&vs[0], &vs[1], &vs[2]);
    let detail = || b.node.st.hearth.detail(&g).unwrap();
    let d = detail();
    assert!(d.versions.iter().all(|v| v.available), "Bob a les trois mondes");
    // La place mesurée, ce sont les blobs (3 x 60 Ko), pas les quelques Ko d'en-têtes du dossier du groupe. L'écriture des
    // blobs peut finir juste après « monde complet » (machine chargée) : on attend qu'elle soit comptée.
    wait_for("blobs comptés", 30, || detail().settings.disk_bytes >= 180_000).await;
    let full = detail().settings.disk_bytes;

    // Récent : rien n'est libéré, même 13 jours plus tard.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    b.rt().gc_versions_at(g, now + 13 * 86_400).await;
    assert!(vs.iter().all(|v| b.rt().world_complete(v)), "moins de 14 jours depuis la réception : tout reste");

    // La n° 1 est arrivée chez Bob il y a 20 jours : la prochaine synchro (après la n° 4 d'Alice) la libère toute seule.
    let file = b.rt().server_dir(&g).parent().unwrap().join("versions").join(format!("{}.json", v1.id()));
    let old = std::time::SystemTime::now() - Duration::from_secs(20 * 86_400);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    let d4 = a.dir.path().join("monde-4");
    big_world(&d4, 4, 60_000);
    let v4 = a.rt().publish_version(g, &d4, VersionKind::Session, Some((v3.id(), 3)), 60).await.unwrap();
    wait_for("n° 4 chez Bob", 40, || b.rt().head(&g).is_some_and(|h| h.id() == v4.id() && b.rt().world_complete(&h)))
        .await;
    wait_for("n° 1 libérée par la synchro", 40, || !b.rt().world_complete(v1)).await;
    assert!(
        b.rt().world_complete(v2) && b.rt().world_complete(v3) && b.rt().world_complete(&v4),
        "récentes, parent et tête restent"
    );
    let d = detail();
    let avail = |n: u64| d.versions.iter().find(|v| v.number == n).unwrap().available;
    assert_eq!((avail(1), avail(2), avail(3), avail(4)), (false, true, true, true));
    assert!(d.versions.len() == 4, "l'historique garde la ligne de la n° 1");

    // 15 jours plus tard : seules la tête (n° 4) et son parent (n° 3) restent ; la place mesurée baisse.
    b.rt().gc_versions_at(g, now + 15 * 86_400).await;
    assert!(!b.rt().world_complete(v2) && b.rt().world_complete(v3) && b.rt().world_complete(&v4));
    let d = detail();
    assert!(d.versions.iter().filter(|v| v.available).count() == 2);
    assert!(d.settings.disk_bytes < full, "n° 1 et n° 2 libérées : {} contre {full}", d.settings.disk_bytes);
    assert!(d.settings.disk_bytes >= 120_000, "les blobs des deux versions gardées comptent encore");

    for p in &peers {
        p.stop().await;
    }
}

/// Bob était éteint pendant les n° 2 et n° 3 : à son retour il reprend la tête (n° 3) mais pas le monde de la n° 2, dont il
/// n'a que l'en-tête. Alice éteinte, restaurer la n° 2 dit en clair que le contenu n'est plus sur ce PC et que personne ne
/// l'a en ligne, pas l'erreur de transfert ; la page du serveur ne propose pas « Restaurer » (`available` faux) (#96).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restaurer_un_monde_absent_sans_personne_en_ligne_le_dit_en_clair() {
    let (mut peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let d1 = peers[0].dir.path().join("monde-1");
    big_world(&d1, 1, 10_000);
    let v1 = peers[0].rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob", 40, || {
        peers[1].rt().head(&g).is_some_and(|h| h.id() == v1.id() && peers[1].rt().world_complete(&h))
    })
    .await;
    peers[1].stop().await;
    let mut parent = (v1.id(), 1);
    let mut vs = Vec::new();
    for n in 2..=3u8 {
        let d = peers[0].dir.path().join(format!("monde-{n}"));
        big_world(&d, n, 10_000);
        let v = peers[0].rt().publish_version(g, &d, VersionKind::Session, Some(parent), 60).await.unwrap();
        parent = (v.id(), u64::from(n));
        vs.push(v);
    }
    let v3 = vs.pop().unwrap();
    let v2 = vs.pop().unwrap();
    peers[1].restart().await;
    peers[1].rt().probe_all().await;
    let b = &peers[1];
    wait_for("n° 3 complète chez Bob", 60, || {
        b.rt().head(&g).is_some_and(|h| h.id() == v3.id() && b.rt().world_complete(&h))
    })
    .await;
    assert!(!b.rt().world_complete(&v2), "seule la tête est rapatriée : Bob n'a que l'en-tête de la n° 2");
    peers[0].stop().await;
    b.rt().probe_all().await;
    let d = b.node.st.hearth.detail(&g).unwrap();
    assert!(d.versions.iter().find(|v| v.number == 2).is_some_and(|v| !v.available), "la n° 2 n'a pas de contenu ici");
    assert!(d.versions.iter().find(|v| v.number == 1).is_some_and(|v| v.available));
    let err = b.node.st.hearth_restore(&id, &v2.id().to_hex()).await.unwrap_err();
    assert!(err.contains("n'est plus sur ce PC"), "{err}");
    b.stop().await;
}

/// Deux points de reprise de la même lignée en file : seul le dernier est envoyé (la Session, elle, n'est jamais
/// regroupée). Bob, hors ligne pendant ce temps, reçoit le dernier, rattrape l'en-tête du premier auprès d'Alice, et la
/// file d'Alice se vide.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn file_d_envoi_ne_garde_que_le_dernier_point_de_reprise() {
    let (mut peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let d1 = peers[0].dir.path().join("monde-1");
    small_world(&d1, "monde n° 1");
    let v1 = peers[0].rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob", 40, || {
        peers[1].rt().head(&g).is_some_and(|h| h.id() == v1.id() && peers[1].rt().world_complete(&h))
    })
    .await;
    peers[1].stop().await;
    let mut parent = (v1.id(), 1);
    let mut cps = Vec::new();
    for n in 2..=3u64 {
        let d = peers[0].dir.path().join(format!("monde-{n}"));
        small_world(&d, &format!("point de reprise n° {n}"));
        let v = peers[0].rt().publish_version(g, &d, VersionKind::Checkpoint, Some(parent), 60).await.unwrap();
        parent = (v.id(), n);
        cps.push(v);
    }
    let (c3, c2) = (cps.pop().unwrap(), cps.pop().unwrap());
    let a = &peers[0];
    let queued: Vec<u64> = a.rt().outbox().pending().iter().map(|e| e.version.header.number).collect();
    assert!(
        queued.contains(&3) && !queued.contains(&2),
        "le point de reprise n° 2 est remplacé par le n° 3 : {queued:?}"
    );
    assert_eq!(queued.len(), a.rt().pending_outbox());

    peers[1].restart().await;
    peers[1].rt().probe_all().await;
    let b = &peers[1];
    wait_for("le point de reprise n° 3 est complet chez Bob", 60, || {
        b.rt().head(&g).is_some_and(|h| h.id() == c3.id() && b.rt().world_complete(&h))
    })
    .await;
    assert!(b.rt().version(&g, &c2.id()).is_some(), "Bob a rattrapé l'en-tête du n° 2 auprès d'Alice");
    peers[0].rt().probe_all().await;
    wait_for("file d'Alice vidée", 40, || peers[0].rt().pending_outbox() == 0).await;
    let _ = id;
    for p in &peers {
        p.stop().await;
    }
}

/// Une version bien plus grosse que la précédente (plus de 3 fois + 2 Gio, `Oversize`) est refusée par Bob sans qu'il en
/// tire un octet : Alice le sait tout de suite, ne la repousse plus, l'affiche (`outbox_failed`) et « Quitter » n'attend pas
/// cinq minutes. La version reste en file et épinglée (Bob pourra la tirer chez elle après un « Jouer » confirmé).
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn file_d_envoi_refus_explicite_d_une_version_trop_grosse() {
    let (peers, g, id) = group_of(&["Alice", "Bob"]).await;
    let (a, b) = (&peers[0], &peers[1]);
    let d1 = a.dir.path().join("monde-1");
    small_world(&d1, "monde n° 1");
    let v1 = a.rt().publish_version(g, &d1, VersionKind::Session, None, 60).await.unwrap();
    wait_for("n° 1 complète chez Bob", 40, || {
        b.rt().head(&g).is_some_and(|h| h.id() == v1.id() && b.rt().world_complete(&h))
    })
    .await;
    wait_for("file d'Alice vidée", 40, || a.rt().pending_outbox() == 0).await;
    // 2,5 Gio annoncés pour un monde de quelques octets : l'en-tête est signé, le contenu n'existe pas (et n'est jamais lu).
    let v2 = a.rt().record_version(g, VersionKind::Session, Some((v1.id(), 1)), 90, [9; 32], 5 * (1 << 29)).unwrap();
    wait_for("la version est refusée pour de bon", 40, || {
        a.rt().outbox().pending().iter().any(|e| e.id() == v2.id() && e.failed.is_some())
    })
    .await;
    let e = a.rt().outbox().pending().into_iter().find(|e| e.id() == v2.id()).unwrap();
    assert_eq!(e.failed.as_deref(), Some("oversize"));
    assert_eq!(e.attempts, 1, "une seule remise : le refus arrête les tentatives");
    assert!(!b.rt().world_complete(&v2), "Bob n'a rien tiré");
    let d = a.node.st.hearth.detail(&g).unwrap();
    assert_eq!(d.settings.outbox_pending, 1);
    assert!(
        d.settings.outbox_failed.as_deref().is_some_and(|t| t.contains("n'a pas été envoyée")),
        "{:?}",
        d.settings.outbox_failed
    );
    // Aucune nouvelle tentative : ni sur réveil, ni au passage suivant de la boucle.
    a.rt().outbox().wake();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(a.rt().outbox().pending().iter().find(|e| e.id() == v2.id()).unwrap().attempts, 1);
    assert!(
        a.rt().outbox().pinned_collections().iter().any(|(_, c)| *c == v2.header.collection),
        "la version reste épinglée"
    );
    // Quitter ne patiente pas : la version refusée ne partira pas toute seule.
    a.close_game();
    let t = std::time::Instant::now();
    assert_eq!(a.node.st.hearth_leave(&id, false).await.unwrap_err(), LeaveError::OutboxPending);
    assert!(t.elapsed() < Duration::from_secs(30), "pas d'attente de 5 minutes ({:?})", t.elapsed());
    for p in &peers {
        p.stop().await;
    }
}
