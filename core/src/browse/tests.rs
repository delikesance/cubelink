use super::*;
use crate::types::LoaderSpec;
use serde_json::json;
use sha2::{Digest, Sha512};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn providers(mr: &MockServer, cf: &MockServer) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback: true,
    }
}

fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

fn inst(loader: Loader) -> Instance {
    Instance {
        id: "i1".into(),
        name: "t".into(),
        minecraft: "1.20.1".into(),
        loader: LoaderSpec { loader, version: "1".into() },
        ram_mb: 2048,
        mod_count: 0,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: None,
    }
}

struct Env {
    _d: tempfile::TempDir,
    store: PathBuf,
    index: StoreIndex,
    game: PathBuf,
}

fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(store.join("index.sqlite")).unwrap();
    let game = d.path().join("inst").join("minecraft");
    std::fs::create_dir_all(&game).unwrap();
    Env { _d: d, store, index, game }
}

fn dlo() -> DlOptions {
    DlOptions { attempts: 1, ..Default::default() }
}

fn input(source: BrowseSource, id: &str, kind: BrowseKind) -> BrowseInstallInput {
    BrowseInstallInput { source, id: id.into(), kind, version_id: None, instance_id: Some("i1".into()), ram_mb: None }
}

async fn serve(s: &MockServer, p: &str, body: &[u8]) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(s)
        .await;
}

fn mr_version(
    s: &MockServer,
    id: &str,
    project: &str,
    file: &str,
    body: &[u8],
    deps: serde_json::Value,
    date: &str,
) -> serde_json::Value {
    json!({"id": id, "project_id": project, "name": format!("v {id}"), "version_number": "1", "date_published": date,
               "game_versions": ["1.20.1"], "loaders": ["fabric"],
               "files": [{"url": format!("{}/cdn/{file}", s.uri()), "filename": file, "primary": true, "size": body.len(),
                          "hashes": {"sha1": "", "sha512": sha512(body)}}],
               "dependencies": deps})
}

#[tokio::test]
async fn search_modrinth_maps_hits_and_clamps_limit() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
            .and(path("/v2/search"))
            .and(query_param("limit", "50"))
            .and(query_param("index", "downloads"))
            .and(query_param("facets", r#"[["versions:1.20.1"],["categories:fabric"],["project_type:mod"]]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hits": [
                {"project_id": "P1", "slug": "sodium", "title": "Sodium", "description": "fast", "downloads": 7, "icon_url": "https://cdn.modrinth.com/i.png", "author": "jelly"}
            ], "total_hits": 321})))
            .expect(1)
            .mount(&mr)
            .await;
    let q = BrowseQuery {
        source: BrowseSource::Modrinth,
        kind: BrowseKind::Mod,
        query: " ".into(),
        minecraft: Some("1.20.1".into()),
        loader: Some("fabric".into()),
        sort: Some("downloads".into()),
        offset: 0,
        limit: 500,
    };
    let r = search(&providers(&mr, &cf), &q).await.unwrap();
    assert_eq!(r.total, 321);
    let h = &r.hits[0];
    assert_eq!(
        (h.id.as_str(), h.name.as_str(), h.author.as_str(), h.downloads, h.downloadable),
        ("P1", "Sodium", "jelly", 7, true)
    );
    assert_eq!(h.page_url, "https://modrinth.com/mod/sodium");
    assert_eq!(h.icon_url.as_deref(), Some("https://cdn.modrinth.com/i.png"));
    let v = serde_json::to_value(h).unwrap();
    assert_eq!((v["source"].as_str(), v["kind"].as_str()), (Some("modrinth"), Some("mod")));
}

#[tokio::test]
async fn search_curseforge_flags_non_distributable_and_ignores_loader_for_shaders() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(query_param("classId", "6552"))
            .and(query_param("index", "10"))
            .and(query_param("pageSize", "5"))
            .and(query_param("sortField", "3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
                {"id": 11, "name": "Shade", "summary": "s", "links": {"websiteUrl": "https://www.curseforge.com/minecraft/shaders/shade"},
                 "authors": [{"name": "a"}], "logo": {"thumbnailUrl": "https://media.forgecdn.net/x.png"}, "downloadCount": 1500.7, "allowModDistribution": false},
                {"id": 12, "name": "Open", "downloadCount": 1.0}
            ], "pagination": {"totalCount": 2}})))
            .expect(1)
            .mount(&cf)
            .await;
    let q = BrowseQuery {
        source: BrowseSource::Curseforge,
        kind: BrowseKind::Shader,
        query: "".into(),
        minecraft: None,
        loader: Some("fabric".into()),
        sort: Some("updated".into()),
        offset: 10,
        limit: 5,
    };
    let r = search(&providers(&mr, &cf), &q).await.unwrap();
    assert_eq!(r.total, 2);
    assert!(!r.hits[0].downloadable && r.hits[1].downloadable);
    assert_eq!((r.hits[0].downloads, r.hits[0].id.as_str()), (1500, "11"));
    assert_eq!(r.hits[1].page_url, "https://www.curseforge.com/minecraft");
    // Entrées invalides.
    let bad = BrowseQuery { loader: Some("zzz".into()), kind: BrowseKind::Mod, ..q.clone() };
    assert!(search(&providers(&mr, &cf), &bad).await.is_err());
    let bad = BrowseQuery { minecraft: Some("1.20/../x".into()), ..q };
    assert!(search(&providers(&mr, &cf), &bad).await.is_err());
}

fn quilt_query(source: BrowseSource, kind: BrowseKind, loader: &str) -> BrowseQuery {
    BrowseQuery {
        source,
        kind,
        query: "sodium".into(),
        minecraft: Some("1.20.1".into()),
        loader: Some(loader.into()),
        sort: None,
        offset: 0,
        limit: 5,
    }
}

#[tokio::test]
async fn search_modrinth_quilt_includes_fabric_for_mods_but_not_modpacks() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let empty = || ResponseTemplate::new(200).set_body_json(json!({"hits": [], "total_hits": 0}));
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param(
            "facets",
            r#"[["versions:1.20.1"],["categories:quilt","categories:fabric"],["project_type:mod"]]"#,
        ))
        .respond_with(empty())
        .expect(1)
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/search"))
        .and(query_param("facets", r#"[["versions:1.20.1"],["categories:quilt"],["project_type:modpack"]]"#))
        .respond_with(empty())
        .expect(1)
        .mount(&mr)
        .await;
    let p = providers(&mr, &cf);
    search(&p, &quilt_query(BrowseSource::Modrinth, BrowseKind::Mod, "quilt")).await.unwrap();
    search(&p, &quilt_query(BrowseSource::Modrinth, BrowseKind::Modpack, "quilt")).await.unwrap();
}

#[tokio::test]
async fn search_curseforge_quilt_sends_no_loader_filter_fabric_keeps_it() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let empty = || ResponseTemplate::new(200).set_body_json(json!({"data": [], "pagination": {"totalCount": 0}}));
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(query_param("modLoaderType", "4"))
        .respond_with(empty())
        .expect(1)
        .mount(&cf)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/mods/search"))
        .and(query_param("modLoaderType", "5"))
        .respond_with(empty())
        .expect(1)
        .mount(&cf)
        .await;
    Mock::given(method("GET")).and(path("/v1/mods/search")).respond_with(empty()).expect(1).mount(&cf).await;
    let p = providers(&mr, &cf);
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Mod, "fabric")).await.unwrap();
    // Modpack Quilt : loader exact (5).
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Modpack, "quilt")).await.unwrap();
    // Mod Quilt : aucun modLoaderType (reçu par le mock sans matcher).
    search(&p, &quilt_query(BrowseSource::Curseforge, BrowseKind::Mod, "quilt")).await.unwrap();
    let reqs = cf.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(!reqs[2].url.query().unwrap_or("").contains("modLoaderType"), "{:?}", reqs[2].url);
}

#[tokio::test]
async fn versions_modrinth_sorted_filtered_and_cf_downloadable() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let a = mr_version(&mr, "old", "P", "a-1.jar", b"1", json!([]), "2023-01-01T00:00:00Z");
    let mut b = mr_version(&mr, "new", "P", "a-2.jar", b"2", json!([]), "2024-01-01T00:00:00Z");
    b["loaders"] = json!(["fabric", "quilt"]);
    let mut c = mr_version(&mr, "forge", "P", "a-f.jar", b"3", json!([]), "2025-01-01T00:00:00Z");
    c["loaders"] = json!(["forge"]);
    Mock::given(method("GET"))
        .and(path("/v2/project/P/version"))
        .and(query_param("loaders", r#"["fabric"]"#))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([a, c, b])))
        .mount(&mr)
        .await;
    let p = providers(&mr, &cf);
    let v = versions(&p, "modrinth", "P", "mod", Some("1.20.1"), Some("fabric")).await.unwrap();
    assert_eq!(v.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["new", "old"]);
    assert_eq!(v[0].name, "v new");
    assert!(v[0].downloadable);
    assert!(versions(&p, "nope", "P", "mod", None, None).await.is_err());
    assert!(versions(&p, "modrinth", "P", "weird", None, None).await.is_err());

    Mock::given(method("GET"))
            .and(path("/v1/mods/9/files"))
            .and(query_param("modLoaderType", "4"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
                {"id": 1, "displayName": "A", "fileName": "a.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]},
                {"id": 2, "displayName": "B", "fileName": "b.jar", "fileDate": "2024-02-01T00:00:00Z", "downloadUrl": "https://edge.forgecdn.net/b.jar", "gameVersions": ["1.20.1", "Fabric"]},
                {"id": 3, "displayName": "C", "fileName": "c.jar", "fileDate": "2024-03-01T00:00:00Z", "downloadUrl": "https://edge.forgecdn.net/c.jar", "gameVersions": ["1.19.2", "Fabric"]}
            ]})))
            .mount(&cf)
            .await;
    let v = versions(&p, "curseforge", "9", "mod", Some("1.20.1"), Some("fabric")).await.unwrap();
    assert_eq!(v.iter().map(|x| (x.id.as_str(), x.downloadable)).collect::<Vec<_>>(), vec![("2", true), ("1", false)]);
    assert_eq!(v[0].minecraft, vec!["1.20.1"]);
    assert_eq!(v[0].loaders, vec!["fabric"]);
}

#[tokio::test]
async fn install_modrinth_mod_with_required_dependency() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let (main_body, dep_body) = (b"MAIN JAR".to_vec(), b"DEP JAR".to_vec());
    let deps = json!([
        {"project_id": "DEP", "version_id": null, "dependency_type": "required"},
        {"project_id": "OPT", "version_id": null, "dependency_type": "optional"}
    ]);
    let v = mr_version(&mr, "m1", "MAIN", "main-1.0.jar", &main_body, deps, "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    let dv = mr_version(&mr, "d1", "DEP", "dep-2.jar", &dep_body, json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/DEP/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([dv])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/main-1.0.jar", &main_body).await;
    serve(&mr, "/cdn/dep-2.jar", &dep_body).await;
    let e = env();
    let prog = std::sync::Mutex::new(Vec::new());
    let cb = |d: u32, t: u32, l: &str| prog.lock().unwrap().push((d, t, l.to_string()));
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &cb,
    )
    .await
    .unwrap();
    assert_eq!(r.installed.len(), 2);
    assert!(r.installed.contains(&"main-1.0.jar".to_string()) && r.installed.contains(&"dep-2.jar".to_string()));
    assert!(r.missing.is_empty());
    assert_eq!(std::fs::read(e.game.join("mods/main-1.0.jar")).unwrap(), main_body);
    assert_eq!(std::fs::read(e.game.join("mods/dep-2.jar")).unwrap(), dep_body);
    assert!(!e.game.join("mods/opt.jar").exists());
    let prov = mods::read_provenance(&e.game);
    assert_eq!(prov["main-1.0.jar"], Provenance { source: "modrinth".into(), id: "MAIN".into() });
    assert_eq!(prov["dep-2.jar"].id, "DEP");
    {
        let pr = prog.lock().unwrap();
        assert_eq!(pr.first().map(|x| (x.0, x.1)), Some((0, 2)));
        assert_eq!(pr.last().map(|x| (x.0, x.1)), Some((2, 2)));
        // Réinstaller une version plus récente retire l'ancienne.
    }

    let v2 = mr_version(&mr, "m2", "MAIN", "main-2.0.jar", b"NEW", json!([]), "2025-01-01T00:00:00Z");
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v2])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/main-2.0.jar", b"NEW").await;
    install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert!(!e.game.join("mods/main-1.0.jar").exists() && e.game.join("mods/main-2.0.jar").is_file());
    assert!(e.game.join("mods/dep-2.jar").is_file());
}

#[tokio::test]
async fn hash_mismatch_installs_nothing() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let v = mr_version(&mr, "m1", "MAIN", "x.jar", b"expected", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/x.jar", b"tampered").await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await;
    assert!(r.is_err());
    assert!(!e.game.join("mods").exists() || std::fs::read_dir(e.game.join("mods")).unwrap().count() == 0);
}

#[tokio::test]
async fn install_curseforge_mod_with_dep_and_non_downloadable() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let (body, dep_body) = (b"CF MOD".to_vec(), b"CF DEP".to_vec());
    let files = json!({"data": [
        {"id": 100, "modId": 1, "displayName": "M", "fileName": "cfmod.jar", "fileDate": "2024-01-01T00:00:00Z",
         "downloadUrl": format!("{}/dl/cfmod.jar", cf.uri()), "fileLength": body.len(), "hashes": [],
         "gameVersions": ["1.20.1", "Fabric"],
         "dependencies": [{"modId": 2, "relationType": 3}, {"modId": 3, "relationType": 3}, {"modId": 4, "relationType": 2}]}
    ]});
    let dep_files = json!({"data": [
        {"id": 200, "modId": 2, "fileName": "cfdep.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": format!("{}/dl/cfdep.jar", cf.uri()),
         "gameVersions": ["1.20.1", "Fabric"]}
    ]});
    let closed = json!({"data": [
        {"id": 300, "modId": 3, "fileName": "closed.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]}
    ]});
    for (m, b) in [(1, files), (2, dep_files), (3, closed)] {
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/{m}/files")))
            .respond_with(ResponseTemplate::new(200).set_body_json(b))
            .mount(&cf)
            .await;
    }
    serve(&cf, "/dl/cfmod.jar", &body).await;
    serve(&cf, "/dl/cfdep.jar", &dep_body).await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Curseforge, "1", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(r.installed.len(), 2);
    assert_eq!(r.missing.len(), 1, "{:?}", r.missing);
    assert!(r.missing[0].contains('3'));
    assert!(e.game.join("mods/cfmod.jar").is_file() && e.game.join("mods/cfdep.jar").is_file());
    assert_eq!(mods::read_provenance(&e.game)["cfdep.jar"], Provenance { source: "curseforge".into(), id: "2".into() });

    // Fichier principal non téléchargeable : refus clair, rien n'est posé.
    Mock::given(method("GET")).and(path("/v1/mods/9/files")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [
            {"id": 900, "modId": 9, "fileName": "x.jar", "fileDate": "2024-01-01T00:00:00Z", "downloadUrl": null, "gameVersions": ["1.20.1", "Fabric"]}
        ]}))).mount(&cf).await;
    let e2 = env();
    let err = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Curseforge, "9", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e2.game,
        &e2.store,
        &e2.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("CurseForge"), "{err}");
    assert!(!e2.game.join("mods").exists());
}

#[tokio::test]
async fn install_resourcepack_and_no_compatible_version() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK zip".to_vec();
    let mut v = mr_version(
        &mr,
        "r1",
        "RP",
        "pack.zip",
        &body,
        json!([{"project_id": "X", "dependency_type": "required"}]),
        "2024-01-01T00:00:00Z",
    );
    v["loaders"] = json!(["minecraft"]);
    Mock::given(method("GET"))
        .and(path("/v2/project/RP/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/pack.zip", &body).await;
    let e = env();
    let r = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "RP", BrowseKind::Resourcepack),
        &inst(Loader::Forge),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(r.installed, vec!["pack.zip"]);
    assert!(e.game.join("resourcepacks/pack.zip").is_file());
    assert_eq!(
        mods::read_provenance(&e.game)["resourcepacks/pack.zip"],
        Provenance { source: "modrinth".into(), id: "RP".into() }
    );

    Mock::given(method("GET"))
        .and(path("/v2/project/NONE/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&mr)
        .await;
    let err = install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "NONE", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::NotFound(_)), "{err}");
    assert!(install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "RP", BrowseKind::Modpack),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {}
    )
    .await
    .is_err());
}

/// Installe `file` (contenu `body`) comme version unique du projet `id` pour un pack de ressources ou un shader.
async fn install_pack(
    mr: &MockServer,
    cf: &MockServer,
    e: &Env,
    kind: BrowseKind,
    id: &str,
    file: &str,
    body: &[u8],
) -> Result<InstallReport> {
    let mut v = mr_version(mr, &format!("v-{file}"), id, file, body, json!([]), "2024-01-01T00:00:00Z");
    v["loaders"] = json!(["minecraft"]);
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path(format!("/v2/project/{id}/version")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(mr)
        .await;
    serve(mr, &format!("/cdn/{file}"), body).await;
    install_content(
        &providers(mr, cf),
        &input(BrowseSource::Modrinth, id, kind),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
}

#[tokio::test]
async fn new_pack_version_replaces_old_and_is_tracked() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let e = env();
    // Un mod du même projet (même id) et un autre shader ne doivent pas être touchés.
    std::fs::create_dir_all(e.game.join("mods")).unwrap();
    std::fs::write(e.game.join("mods/same-id.jar"), b"jar").unwrap();
    mods::record_provenance(
        &e.game,
        &[("same-id.jar".into(), Provenance { source: "modrinth".into(), id: "SH".into() })],
    )
    .unwrap();
    install_pack(&mr, &cf, &e, BrowseKind::Shader, "OTHER", "other.zip", b"O").await.unwrap();

    for (kind, dir) in [(BrowseKind::Shader, "shaderpacks"), (BrowseKind::Resourcepack, "resourcepacks")] {
        install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.1.zip", b"one").await.unwrap();
        assert!(e.game.join(dir).join("pack-r5.1.zip").is_file());
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.1.zip"]);
        // Réinstaller le même fichier : un seul zip, pas d'erreur.
        install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.1.zip", b"one").await.unwrap();
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.1.zip"]);
        // Nouvelle version : l'ancienne disparaît, la provenance suit.
        let r = install_pack(&mr, &cf, &e, kind, "SH", "pack-r5.2.zip", b"two").await.unwrap();
        assert_eq!(r.installed, vec!["pack-r5.2.zip"]);
        assert!(!e.game.join(dir).join("pack-r5.1.zip").exists());
        assert_eq!(std::fs::read(e.game.join(dir).join("pack-r5.2.zip")).unwrap(), b"two");
        assert_eq!(mods::files_of_project_in(&e.game, dir, "modrinth", "SH"), vec!["pack-r5.2.zip"]);
    }
    // Les deux dossiers sont indépendants, le mod et l'autre pack intacts.
    assert!(e.game.join("shaderpacks/pack-r5.2.zip").is_file() && e.game.join("resourcepacks/pack-r5.2.zip").is_file());
    assert!(e.game.join("shaderpacks/other.zip").is_file());
    assert!(e.game.join("mods/same-id.jar").is_file());
    assert_eq!(mods::files_of_project(&e.game, "modrinth", "SH"), vec!["same-id.jar"]);
    // browse_check : l'état « installé » suit les fichiers réellement présents, par dossier et par type.
    let chk = |k, id: &str| installed_check(&e.game, k, BrowseSource::Modrinth, id).installed;
    assert_eq!(chk(BrowseKind::Shader, "SH"), vec!["pack-r5.2.zip"]);
    assert_eq!(chk(BrowseKind::Resourcepack, "SH"), vec!["pack-r5.2.zip"]);
    assert!(chk(BrowseKind::Modpack, "SH").is_empty() && chk(BrowseKind::Mod, "SH").is_empty());
    assert!(chk(BrowseKind::Shader, "INCONNU").is_empty());
    assert!(installed_check(&e.game, BrowseKind::Shader, BrowseSource::Curseforge, "SH").installed.is_empty());
    std::fs::remove_file(e.game.join("shaderpacks/pack-r5.2.zip")).unwrap(); // supprimé à la main : plus « installé »
    assert!(chk(BrowseKind::Shader, "SH").is_empty());
    assert_eq!(chk(BrowseKind::Resourcepack, "SH"), vec!["pack-r5.2.zip"]);
    std::fs::write(e.game.join("shaderpacks/pack-r5.2.zip"), b"two").unwrap();
    let n = std::fs::read_dir(e.game.join("shaderpacks")).unwrap().count();
    assert_eq!(n, 2, "pack-r5.2.zip et other.zip seulement");
}

#[tokio::test]
async fn refuses_bad_hosts_names_and_custom_conflict() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let strict = Providers { allow_loopback: false, ..providers(&mr, &cf) };
    let mut v = mr_version(&mr, "m1", "MAIN", "x.jar", b"x", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v.clone()])))
        .mount(&mr)
        .await;
    let e = env();
    let err = install_content(
        &strict,
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("hôte"), "{err}");

    for bad in ["../evil.jar", "a/b.jar", "evil.exe", "x.txt"] {
        v["files"][0]["filename"] = json!(bad);
        mr.reset().await;
        Mock::given(method("GET"))
            .and(path("/v2/project/MAIN/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([v.clone()])))
            .mount(&mr)
            .await;
        assert!(
            install_content(
                &providers(&mr, &cf),
                &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
                &inst(Loader::Fabric),
                &e.game,
                &e.store,
                &e.index,
                &dlo(),
                &|_, _, _| {}
            )
            .await
            .is_err(),
            "{bad}"
        );
    }

    // Un mod « custom » de même nom n'est pas écrasé.
    v["files"][0]["filename"] = json!("x.jar");
    mr.reset().await;
    Mock::given(method("GET"))
        .and(path("/v2/project/MAIN/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([v])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/x.jar", b"x").await;
    std::fs::create_dir_all(e.game.join("mods")).unwrap();
    std::fs::write(e.game.join("mods/x.jar"), b"mine").unwrap();
    mods::record_provenance(&e.game, &[("x.jar".into(), Provenance { source: "custom".into(), id: String::new() })])
        .unwrap();
    assert!(install_content(
        &providers(&mr, &cf),
        &input(BrowseSource::Modrinth, "MAIN", BrowseKind::Mod),
        &inst(Loader::Fabric),
        &e.game,
        &e.store,
        &e.index,
        &dlo(),
        &|_, _, _| {}
    )
    .await
    .is_err());
    assert_eq!(std::fs::read(e.game.join("mods/x.jar")).unwrap(), b"mine");
}

#[tokio::test]
async fn fetch_modpack_downloads_for_both_sources() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK mrpack".to_vec();
    let v = mr_version(&mr, "pk1", "PACK", "My Pack-1.mrpack", &body, json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/version/pk1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v))
        .mount(&mr)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/My%20Pack-1.mrpack"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&mr)
        .await;
    let e = env();
    let tmp = e.store.join("tmp-browse");
    let mut i = input(BrowseSource::Modrinth, "PACK", BrowseKind::Modpack);
    i.version_id = Some("pk1".into());
    i.instance_id = None;
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &i, &e.store, &e.index, &tmp, &dlo(), &|_, _, _| {}).await.unwrap();
    assert_eq!(origin, PackOrigin { source: "modrinth".into(), project_id: "PACK".into(), version_id: "pk1".into() });
    assert_eq!(f.file_name().unwrap(), "My Pack-1.mrpack");
    assert_eq!(std::fs::read(&f).unwrap(), body);

    let zip_body = b"PK cf".to_vec();
    Mock::given(method("GET"))
        .and(path("/v1/mods/50/files/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"data": {"id": 7, "modId": 50, "fileName": "pack.zip", "fileDate": "2024-01-01T00:00:00Z",
                "downloadUrl": format!("{}/dl/pack.zip", cf.uri()), "gameVersions": []}}),
        ))
        .mount(&cf)
        .await;
    serve(&cf, "/dl/pack.zip", &zip_body).await;
    let ci = BrowseInstallInput {
        source: BrowseSource::Curseforge,
        id: "50".into(),
        kind: BrowseKind::Modpack,
        version_id: Some("7".into()),
        instance_id: None,
        ram_mb: None,
    };
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &ci, &e.store, &e.index, &tmp, &dlo(), &|_, _, _| {}).await.unwrap();
    assert_eq!(origin, PackOrigin { source: "curseforge".into(), project_id: "50".into(), version_id: "7".into() });
    assert_eq!(std::fs::read(f).unwrap(), zip_body);
}

#[tokio::test]
async fn fetch_modpack_reports_the_version_it_really_picked() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let body = b"PK mrpack".to_vec();
    // Sans version demandée : la plus récente compatible, et c'est elle qu'on enregistre.
    let old = mr_version(&mr, "old", "PACK", "p-1.mrpack", &body, json!([]), "2023-01-01T00:00:00Z");
    let new = mr_version(&mr, "new", "PACK", "p-2.mrpack", &body, json!([]), "2024-06-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path("/v2/project/mon-pack/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([old, new])))
        .mount(&mr)
        .await;
    serve(&mr, "/cdn/p-2.mrpack", &body).await;
    let e = env();
    let mut i = input(BrowseSource::Modrinth, "mon-pack", BrowseKind::Modpack);
    i.instance_id = None;
    let (f, origin) =
        fetch_modpack(&providers(&mr, &cf), &i, &e.store, &e.index, &e.store.join("tmp-pick"), &dlo(), &|_, _, _| {})
            .await
            .unwrap();
    assert_eq!(f.file_name().unwrap(), "p-2.mrpack");
    // Le project_id est celui du projet (pas le slug saisi), la version celle du fichier téléchargé.
    assert_eq!(origin, PackOrigin { source: "modrinth".into(), project_id: "PACK".into(), version_id: "new".into() });
}

#[tokio::test]
async fn resolve_pack_origin_by_hash() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("pack.mrpack");
    std::fs::write(&file, b"contenu du pack").unwrap();
    let sha1 = crate::unknown_mods::sha1_hex(b"contenu du pack");
    let v = mr_version(&mr, "VER9", "PROJ9", "pack.mrpack", b"x", json!([]), "2024-01-01T00:00:00Z");
    Mock::given(method("GET"))
        .and(path(format!("/v2/version_file/{sha1}")))
        .and(query_param("algorithm", "sha1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v))
        .expect(1)
        .mount(&mr)
        .await;
    let o = resolve_pack_origin(&providers(&mr, &cf), &file).await.unwrap();
    assert_eq!(o, PackOrigin { source: "modrinth".into(), project_id: "PROJ9".into(), version_id: "VER9".into() });
}

#[tokio::test]
async fn resolve_pack_origin_is_none_when_unknown_or_failing() {
    let (mr, cf) = (MockServer::start().await, MockServer::start().await);
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("pack.mrpack");
    std::fs::write(&file, b"pack maison").unwrap();
    // Inconnu de Modrinth (404) : pas d'origine, pas d'erreur.
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&mr).await;
    assert_eq!(resolve_pack_origin(&providers(&mr, &cf), &file).await, None);
    // Erreur serveur : idem.
    let mr2 = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(500)).mount(&mr2).await;
    assert_eq!(resolve_pack_origin(&providers(&mr2, &cf), &file).await, None);
    // Fichier illisible : idem.
    assert_eq!(resolve_pack_origin(&providers(&mr, &cf), &d.path().join("absent.mrpack")).await, None);
}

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
