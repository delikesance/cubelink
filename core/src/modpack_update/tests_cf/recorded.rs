use super::*;

#[tokio::test]
async fn recorded_state_is_used_without_reading_the_old_pack() {
    let e = env().await;
    let (a1, a2) = (cf_mod(1, "a-1.jar", A1), cf_mod(2, "a-2.jar", A2));
    mount_mods(&e, &[&a1, &a2]).await;
    let v1 = cf_zip(&e, "v1", "1.21.1", &[&a1], &[]);
    let v2 = cf_zip(&e, "v2", "1.21.1", &[&a2], &[]);
    let (inst, _) = install(&e, &v1).await;
    let batch_calls = || async {
        e.server.received_requests().await.unwrap().iter().filter(|r| r.url.path() == "/v1/mods/files").count()
    };
    let before = batch_calls().await;
    let recorded = State {
        items: BTreeMap::from([(
            "mods/a-1.jar".to_string(),
            Item {
                path: "mods/a-1.jar".into(),
                digest: Digest { alg: Alg::Sha1, hex: crate::unknown_mods::sha1_hex(A1) },
                source: Source::Index(0),
                provenance: None,
            },
        )]),
    };

    let p = curseforge::prepare(
        &inst,
        Some(recorded),
        Some(&v1),
        &v2,
        &origin("2"),
        &resolver(&e),
        &opts(),
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();

    assert_eq!(p.old_state.items.len(), 1);
    assert_eq!(batch_calls().await - before, 1, "seul le nouveau pack doit être résolu");
    assert!(p.opts.is_some(), "les CDN CurseForge doivent être autorisés");
}

// ---------- Détection ----------
