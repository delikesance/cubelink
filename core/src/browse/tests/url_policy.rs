use super::*;

#[test]
fn url_policy() {
    assert!(check_url("https://cdn.modrinth.com/data/a/b.jar", BrowseSource::Modrinth, false).is_ok());
    assert!(check_url("https://edge.forgecdn.net/files/1/2/a.jar", BrowseSource::Curseforge, false).is_ok());
    assert!(check_url("https://mediafilez.forgecdn.net/files/1/2/a.jar", BrowseSource::Curseforge, false).is_ok());
    assert!(check_url("https://edge.forgecdn.net/a.jar", BrowseSource::Modrinth, false).is_err());
    assert!(check_url("http://cdn.modrinth.com/a.jar", BrowseSource::Modrinth, false).is_err());
    assert!(check_url("https://cdn.modrinth.com.evil.com/a.jar", BrowseSource::Modrinth, false).is_err());
    assert!(check_url("https://user@cdn.modrinth.com/a.jar", BrowseSource::Modrinth, false).is_err());
    assert!(check_url("http://127.0.0.1:1/a.jar", BrowseSource::Modrinth, false).is_err());
    assert!(check_url("http://127.0.0.1:1/a.jar", BrowseSource::Modrinth, true).is_ok());
    assert!(check_url("http://127.0.0.1.evil.com/a.jar", BrowseSource::Modrinth, true).is_err());
}

/// Test MANUEL contre les vraies API : `cargo test -p cubelink-core live_ -- --ignored --nocapture`
/// (CurseForge nécessite `CUBELINK_CF_API_KEY` dans l'environnement).
#[tokio::test]
#[ignore = "réseau réel"]
async fn live_modrinth_and_curseforge() {
    let ua = "Cubelink-live-test";
    let p = Providers { modrinth: ModrinthClient::new(ua), cf: CfApi::new(), allow_loopback: false };
    let mut instance = inst(Loader::Fabric);
    instance.minecraft = "1.21.1".into();
    for (source, query) in [(BrowseSource::Modrinth, "sodium"), (BrowseSource::Curseforge, "appleskin")] {
        let q = BrowseQuery {
            source,
            kind: BrowseKind::Mod,
            query: query.into(),
            minecraft: Some("1.21.1".into()),
            loader: Some("fabric".into()),
            sort: Some("downloads".into()),
            offset: 0,
            limit: 5,
        };
        let page = search(&p, &q).await.expect("recherche");
        println!(
            "[{source:?}] {} résultats, premiers : {:?}",
            page.total,
            page.hits.iter().map(|h| (&h.name, h.downloadable)).collect::<Vec<_>>()
        );
        let hit = page.hits.iter().find(|h| h.downloadable).expect("un résultat téléchargeable");
        let vs =
            versions(&p, hit.source.as_str(), &hit.id, "mod", Some("1.21.1"), Some("fabric")).await.expect("versions");
        println!(
            "[{source:?}] {} : {} versions, plus récente : {:?}",
            hit.name,
            vs.len(),
            vs.first().map(|v| (&v.name, &v.published))
        );
        let e = env();
        let input = BrowseInstallInput {
            source,
            id: hit.id.clone(),
            kind: BrowseKind::Mod,
            version_id: None,
            instance_id: Some("i1".into()),
            ram_mb: None,
        };
        let r =
            install_content(&p, &input, &instance, &e.game, &e.store, &e.index, &DlOptions::default(), &|_, _, _| {})
                .await
                .expect("installation");
        println!("[{source:?}] installés : {:?} ; manquants : {:?}", r.installed, r.missing);
        for f in &r.installed {
            let len = std::fs::metadata(e.game.join("mods").join(f)).expect("fichier posé").len();
            assert!(len > 1000, "{f} trop petit ({len} o)");
        }
    }
    // Quilt 1.20.1 : les mods Fabric (Sodium) doivent apparaître (ticket #78).
    let q = BrowseQuery {
        source: BrowseSource::Modrinth,
        kind: BrowseKind::Mod,
        query: "sodium".into(),
        minecraft: Some("1.20.1".into()),
        loader: Some("quilt".into()),
        sort: Some("downloads".into()),
        offset: 0,
        limit: 10,
    };
    let page = search(&p, &q).await.expect("recherche Quilt");
    println!("[Quilt] {} résultats : {:?}", page.total, page.hits.iter().map(|h| &h.name).collect::<Vec<_>>());
    assert!(page.hits.iter().any(|h| h.name.to_lowercase().contains("sodium")), "Sodium (Fabric) absent sous Quilt");
    // modpacks : recherche + versions seulement (pas d'installation, fichiers volumineux)
    for source in [BrowseSource::Modrinth, BrowseSource::Curseforge] {
        let q = BrowseQuery {
            source,
            kind: BrowseKind::Modpack,
            query: "fabulously optimized".into(),
            minecraft: None,
            loader: None,
            sort: None,
            offset: 0,
            limit: 3,
        };
        let page = search(&p, &q).await.expect("recherche modpack");
        println!("[{source:?}] modpacks : {:?}", page.hits.iter().map(|h| &h.name).collect::<Vec<_>>());
        assert!(!page.hits.is_empty());
    }
}
