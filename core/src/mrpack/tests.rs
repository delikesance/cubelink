use super::*;
use sha2::{Digest, Sha512};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::write::SimpleFileOptions;

const A: &[u8] = b"contenu du mod A";
const B: &[u8] = b"contenu du mod B";

fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

fn build_zip(dir: &Path, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
    let p = dir.join("pack.mrpack");
    let mut w = zip::ZipWriter::new(File::create(&p).unwrap());
    for (n, c) in entries {
        w.start_file(*n, SimpleFileOptions::default()).unwrap();
        w.write_all(c).unwrap();
    }
    w.finish().unwrap();
    p
}

fn file_json(path: &str, url: &str, content: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "path": path, "hashes": {"sha512": sha512(content)}, "downloads": [url], "fileSize": content.len()
    })
}

fn index_json(deps: serde_json::Value, files: Vec<serde_json::Value>) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Mon Pack", "files": files, "dependencies": deps
        }))
        .unwrap()
}

struct Env {
    tmp: tempfile::TempDir,
    instances: InstanceStore,
    store: std::path::PathBuf,
    idx: StoreIndex,
    server: MockServer,
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let idx = StoreIndex::open(store.join("index.db")).unwrap();
    let server = MockServer::start().await;
    for (p, c) in [("/a.jar", A), ("/b.jar", B)] {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(c.to_vec()))
            .mount(&server)
            .await;
    }
    let instances = InstanceStore::new(tmp.path().join("instances"));
    Env { tmp, instances, store, idx, server }
}

fn opts() -> ImportOptions {
    ImportOptions {
        allowed_hosts: vec!["127.0.0.1".into()],
        allow_http: true,
        dl: DlOptions { retry_delay: std::time::Duration::from_millis(5), attempts: 1, ..Default::default() },
        ..Default::default()
    }
}

async fn run(e: &Env, pack: &Path, o: &ImportOptions) -> Result<Instance> {
    import(pack, &e.instances, &e.store, &e.idx, o, None, Arc::new(AtomicBool::new(false))).await
}

fn std_files(e: &Env) -> Vec<serde_json::Value> {
    vec![
        file_json("mods/a.jar", &format!("{}/a.jar", e.server.uri()), A),
        file_json("mods/b.jar", &format!("{}/b.jar", e.server.uri()), B),
    ]
}

#[tokio::test]
async fn imports_fabric_pack_with_override() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "fabric-loader": "0.16.5"}), std_files(&e));
    let pack = build_zip(
        e.tmp.path(),
        &[(INDEX_NAME, &idxj), ("overrides/config/x.toml", b"a=1"), ("client-overrides/options.txt", b"fov:70")],
    );
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let prog: FilesProgress = Arc::new(move |d, t| s2.lock().unwrap().push((d, t)));
    let inst = import(&pack, &e.instances, &e.store, &e.idx, &opts(), Some(prog), Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    assert_eq!(inst.name, "Mon Pack");
    assert_eq!(inst.minecraft, "1.21.1");
    assert_eq!(inst.loader, LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() });
    assert_eq!(inst.mod_count, 2);
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("mods/b.jar")).unwrap(), B);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"a=1");
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:70");
    assert_eq!(seen.lock().unwrap().last(), Some(&(2, 2)));
}

#[tokio::test]
async fn neoforge_loader_and_parse_index() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "neoforge": "21.1.77"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let parsed = parse_index(&pack).unwrap();
    assert_eq!(parsed.files.len(), 2);
    assert_eq!(parsed.loader, LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() });
    assert_eq!(parsed.version_id, "1.0.0");
    let inst = run(&e, &pack, &opts()).await.unwrap();
    assert_eq!(inst.loader.loader, Loader::NeoForge);
}

#[tokio::test]
async fn bad_hash_gives_integrity_and_rollback() {
    let e = env().await;
    let mut files = std_files(&e);
    files[1] = file_json("mods/b.jar", &format!("{}/b.jar", e.server.uri()), b"autre contenu");
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1", "fabric-loader": "0.16.5"}), files);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let err = run(&e, &pack, &opts()).await.unwrap_err();
    match err {
        Error::Integrity { expected, .. } => assert!(expected.contains("mods/b.jar"), "{expected}"),
        other => panic!("{other:?}"),
    }
    assert!(e.instances.list().is_empty());
    assert!(e.instances.list_with_issues().1.is_empty());
}

#[tokio::test]
async fn fallback_url_is_used() {
    let e = env().await;
    let mut f = file_json("mods/a.jar", &format!("{}/missing.jar", e.server.uri()), A);
    f["downloads"].as_array_mut().unwrap().push(serde_json::json!(format!("{}/a.jar", e.server.uri())));
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![f]);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let inst = run(&e, &pack, &opts()).await.unwrap();
    assert_eq!(inst.loader.loader, Loader::Vanilla);
    assert_eq!(inst.mod_count, 1);
}

#[tokio::test]
async fn host_not_allowed_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let err = run(&e, &pack, &ImportOptions::default()).await.unwrap_err();
    assert!(matches!(err, Error::Invalid(ref m) if m.contains("hôte") || m.contains("schéma")), "{err:?}");
    assert!(e.instances.list().is_empty());
    let f = file_json("mods/a.jar", "https://evil.example.com/a.jar", A);
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![f]);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn bad_pack_paths_rejected() {
    let e = env().await;
    let url = format!("{}/a.jar", e.server.uri());
    for bad in [
        "../evil.jar",
        "mods/../../evil.jar",
        "/etc/x.jar",
        "mods\\a.jar",
        "C:/x.jar",
        "mods/x.exe",
        "saves/x.dat",
        "a.jar",
        "mods//a.jar",
    ] {
        let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![file_json(bad, &url, A)]);
        let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
        assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))), "{bad}");
        assert!(parse_index(&pack).is_err(), "{bad}");
    }
    assert!(e.instances.list().is_empty());
}

#[tokio::test]
async fn dangerous_and_slip_overrides_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    for bad in [
        "overrides/run.exe",
        "overrides/scripts/x.BAT",
        "overrides/a.dll",
        "overrides/p.ps1",
        "overrides/c.cmd",
        "overrides/../evil.txt",
        "overrides/a/../../evil.txt",
        "overrides/a\\..\\evil.txt",
        "overrides//abs.txt",
        "overrides/C:evil.txt",
    ] {
        let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj), (bad, b"x")]);
        assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))), "{bad}");
    }
    assert!(e.instances.list().is_empty());
    assert!(!e.tmp.path().join("evil.txt").exists());
}

#[tokio::test]
async fn client_unsupported_is_skipped() {
    let e = env().await;
    let mut files = std_files(&e);
    files[1]["env"] = serde_json::json!({"client": "unsupported", "server": "required"});
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), files);
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let inst = run(&e, &pack, &opts()).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert!(g.join("mods/a.jar").exists());
    assert!(!g.join("mods/b.jar").exists());
}

#[tokio::test]
async fn zip_bomb_rejected() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    let zeros = vec![0u8; 4 * 1024 * 1024];
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj), ("overrides/big.bin", &zeros)]);
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(ref m)) if m.contains("zip bomb")));
    let small = ImportOptions { max_total_bytes: 10, max_ratio: u64::MAX, ..opts() };
    assert!(matches!(run(&e, &pack, &small).await, Err(Error::Invalid(ref m)) if m.contains("zip bomb")));
    assert!(e.instances.list().is_empty());
}

#[tokio::test]
async fn cancellation_rolls_back() {
    let e = env().await;
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), std_files(&e));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, &idxj)]);
    let c = Arc::new(AtomicBool::new(true));
    assert!(matches!(import(&pack, &e.instances, &e.store, &e.idx, &opts(), None, c).await, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
    // Annulation en cours d'import (après le premier fichier, concurrence 1).
    let c = Arc::new(AtomicBool::new(false));
    let c2 = c.clone();
    let prog: FilesProgress = Arc::new(move |_, _| c2.store(true, Ordering::SeqCst));
    let o = ImportOptions { concurrency: 1, ..opts() };
    let r = import(&pack, &e.instances, &e.store, &e.idx, &o, Some(prog), c).await;
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(e.instances.list().is_empty());
    assert!(e.instances.list_with_issues().1.is_empty());
}

#[tokio::test]
async fn missing_or_invalid_index() {
    let e = env().await;
    let pack = build_zip(e.tmp.path(), &[("overrides/a.txt", b"x")]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(ref m)) if m.contains("absent")));
    assert!(matches!(run(&e, &pack, &opts()).await, Err(Error::Invalid(_))));
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, b"{ pas du json")]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let v2 = br#"{"formatVersion":2,"name":"x","files":[],"dependencies":{"minecraft":"1.21.1"}}"#;
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, v2)]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let nomc = br#"{"formatVersion":1,"name":"x","files":[],"dependencies":{}}"#;
    let pack = build_zip(e.tmp.path(), &[(INDEX_NAME, nomc)]);
    assert!(matches!(parse_index(&pack), Err(Error::Invalid(_))));
    let notzip = e.tmp.path().join("nz.mrpack");
    std::fs::write(&notzip, b"pas un zip").unwrap();
    assert!(matches!(parse_index(&notzip), Err(Error::Invalid(_))));
    assert!(e.instances.list().is_empty());
}

fn plain_spec() -> PlainSpec {
    PlainSpec {
        name: "Zip Pack".into(),
        minecraft: "1.20.1".into(),
        loader: LoaderSpec { loader: Loader::Forge, version: "47.2.0".into() },
    }
}

async fn run_plain(e: &Env, pack: &Path) -> Result<Instance> {
    import_plain(pack, &plain_spec(), &e.instances, &e.store, &e.idx, &opts(), Arc::new(AtomicBool::new(false))).await
}

#[tokio::test]
async fn plain_zip_strips_wrapping_dir_and_dot_minecraft() {
    let e = env().await;
    let pack = build_zip(
        e.tmp.path(),
        &[
            ("MyPack/.minecraft/mods/a.jar", A),
            ("MyPack/.minecraft/config/x.toml", b"a=1"),
            ("MyPack/readme.txt", b"x"),
            ("__MACOSX/junk", b"j"),
        ],
    );
    assert_eq!(detect(&pack).unwrap(), PackKind::Plain);
    let inst = run_plain(&e, &pack).await.unwrap();
    assert_eq!(inst.minecraft, "1.20.1");
    assert_eq!(inst.loader.loader, Loader::Forge);
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("config/x.toml")).unwrap(), b"a=1");
    assert!(!g.join("readme.txt").exists());
}

#[tokio::test]
async fn plain_zip_at_root_and_dangerous_rejected() {
    let e = env().await;
    let pack = build_zip(e.tmp.path(), &[("mods/a.jar", A), ("options.txt", b"fov:70")]);
    let inst = run_plain(&e, &pack).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), A);
    assert_eq!(std::fs::read(g.join("options.txt")).unwrap(), b"fov:70");
    let bad = build_zip(e.tmp.path(), &[("mods/a.jar", A), ("evil.exe", b"MZ")]);
    assert!(run_plain(&e, &bad).await.is_err());
    assert_eq!(e.instances.list().len(), 1, "pas d'instance en trop après échec");
}

fn cf_manifest(files: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": true}]},
        "manifestType": "minecraftModpack", "name": "CF Pack", "overrides": "overrides", "files": files
    }))
    .unwrap()
}

async fn cf_redirect(e: &Env, project: u64, file: u64, cdn_path: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/api/v1/mods/{project}/files/{file}/download")))
        .respond_with(
            ResponseTemplate::new(307).insert_header("Location", format!("{}{cdn_path}", e.server.uri()).as_str()),
        )
        .mount(&e.server)
        .await;
}

async fn run_cf(e: &Env, pack: &Path) -> Result<CfImportResult> {
    let cf = CfResolver::with_base_url(e.server.uri());
    import_curseforge(pack, &cf, &e.instances, &e.store, &e.idx, &opts(), None, Arc::new(AtomicBool::new(false))).await
}

#[tokio::test]
async fn curseforge_pack_end_to_end_without_key() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/files/0/77/abc%20d.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 77, "/files/0/77/abc%20d.jar?api-key=zz").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 1, "fileID": 77, "required": true}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest), ("overrides/config/y.toml", b"b=2")]);
    assert_eq!(detect(&pack).unwrap(), PackKind::CurseForge);
    let r = run_cf(&e, &pack).await.unwrap();
    assert!(r.missing.is_empty(), "{:?}", r.missing);
    assert_eq!(r.instance.name, "CF Pack");
    assert_eq!(r.instance.loader, LoaderSpec { loader: Loader::Forge, version: "47.2.0".into() });
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/abc d.jar")).unwrap(), b"abc");
    assert_eq!(std::fs::read(g.join("config/y.toml")).unwrap(), b"b=2");
}

#[tokio::test]
async fn curseforge_missing_mod_does_not_fail_import() {
    let e = env().await;
    // 1 : OK ; 2 : 404 ; 3 : redirection vers un hôte non autorisé ; 4 : CDN qui répond 404.
    Mock::given(method("GET"))
        .and(path("/files/0/1/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/0/4/gone.jar"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 1, "/files/0/1/ok.jar").await;
    Mock::given(method("GET"))
        .and(path("/api/v1/mods/2/files/2/download"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/mods/3/files/3/download"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", "https://evil.example.com/files/0/3/x.jar"))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 4, 4, "/files/0/4/gone.jar").await;
    let manifest = cf_manifest(serde_json::json!([
        {"projectID": 1, "fileID": 1}, {"projectID": 2, "fileID": 2}, {"projectID": 3, "fileID": 3}, {"projectID": 4, "fileID": 4}
    ]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest)]);
    let r = run_cf(&e, &pack).await.unwrap();
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/ok.jar")).unwrap(), b"ok");
    let mut miss = r.missing.clone();
    miss.sort();
    assert_eq!(miss, vec!["gone.jar", "projet 2 / fichier 2", "projet 3 / fichier 3"]);
    assert_eq!(e.instances.list().len(), 1);
}

#[tokio::test]
async fn curseforge_skips_mod_already_in_overrides() {
    let e = env().await;
    // Le CDN ne doit jamais être appelé : le jar est dans les overrides.
    Mock::given(method("GET"))
        .and(path("/files/0/9/in.jar"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&e.server)
        .await;
    cf_redirect(&e, 9, 9, "/files/0/9/in.jar").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 9, "fileID": 9}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest), ("overrides/mods/in.jar", b"embarque")]);
    let r = run_cf(&e, &pack).await.unwrap();
    assert!(r.missing.is_empty());
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/in.jar")).unwrap(), b"embarque");
}

#[tokio::test]
async fn curseforge_cancel_rolls_back() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/files/0/1/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 1, 1, "/files/0/1/ok.jar").await;
    let manifest = cf_manifest(serde_json::json!([{"projectID": 1, "fileID": 1}]));
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest)]);
    let cf = CfResolver::with_base_url(e.server.uri());
    let r =
        import_curseforge(&pack, &cf, &e.instances, &e.store, &e.idx, &opts(), None, Arc::new(AtomicBool::new(true)))
            .await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
}

// ---------- Provenance (#51) ----------

fn prov(source: &str, id: &str) -> Provenance {
    Provenance { source: source.into(), id: id.into() }
}

fn urls(u: &str) -> Vec<String> {
    vec![u.to_string()]
}

#[test]
fn modrinth_project_from_cdn_url() {
    let ok = urls("https://cdn.modrinth.com/data/P7dR8mSH/versions/abcd1234/fabric-api-0.92.2+1.20.1.jar");
    assert_eq!(modrinth_project_from_url(&ok), Some(prov("modrinth", "P7dR8mSH")));
    // Le premier miroir reconnu gagne.
    let mixed = vec!["https://github.com/x/y/releases/download/1/a.jar".to_string(), ok[0].clone()];
    assert_eq!(modrinth_project_from_url(&mixed), Some(prov("modrinth", "P7dR8mSH")));
    for bad in [
        "https://github.com/x/y/releases/download/1/a.jar",
        "https://cdn.modrinth.com.evil.tld/data/P7dR8mSH/versions/v/a.jar",
        "https://evil.tld/cdn.modrinth.com/data/P7dR8mSH/versions/v/a.jar",
        "https://user@cdn.modrinth.com:8443/data/P7dR8mSH/versions/v/a.jar",
        "http://cdn.modrinth.com/data/P7dR8mSH/versions/v/a.jar",
        "https://cdn.modrinth.com/other/P7dR8mSH/versions/v/a.jar",
        "https://cdn.modrinth.com/data//versions/v/a.jar",
        "https://cdn.modrinth.com/data/P7d..R8mSH/versions/v/a.jar",
        "https://cdn.modrinth.com/data/P7dR8mSHP7dR8mSHX/versions/v/a.jar",
        "https://cdn.modrinth.com/data/P7dR8mSH/files/v/a.jar",
        "https://cdn.modrinth.com/data/P7dR8mSH",
        "pas une url",
    ] {
        assert_eq!(modrinth_project_from_url(&urls(bad)), None, "{bad}");
    }
}

#[test]
fn index_files_carry_modrinth_provenance_only_for_the_official_cdn() {
    let content: &[u8] = b"x";
    let files = vec![
        file_json("mods/fabric-api.jar", "https://cdn.modrinth.com/data/P7dR8mSH/versions/v1/fabric-api.jar", content),
        file_json("mods/gh.jar", "https://github.com/x/y/releases/download/1/gh.jar", content),
    ];
    let idx = parse_index_bytes(&index_json(serde_json::json!({"minecraft": "1.21.1"}), files)).unwrap();
    assert_eq!(idx.files[0].provenance, Some(prov("modrinth", "P7dR8mSH")));
    assert_eq!(idx.files[1].provenance, None);
}

#[test]
fn mod_jar_name_only_for_direct_jars() {
    assert_eq!(mod_jar_name("mods/a.jar"), Some("a.jar"));
    assert_eq!(mod_jar_name("mods/A.JAR"), Some("A.JAR"));
    assert_eq!(mod_jar_name("mods/sub/a.jar"), None);
    assert_eq!(mod_jar_name("mods/a.jar.disabled"), None);
    assert_eq!(mod_jar_name("resourcepacks/a.zip"), None);
    assert_eq!(mod_jar_name("config/a.jar"), None);
}

/// Import d'un index construit à la main (les URL loopback ne sont pas celles du CDN Modrinth) :
/// exerce vraiment `run_import` (téléchargement, magasin, écriture de `.cubelink-mods.json`).
async fn import_with_provenance(
    e: &Env,
    files: Vec<(&str, &str, Option<Provenance>)>,
    zip_entries: &[(&str, &[u8])],
    cancel: bool,
) -> Result<(Instance, Vec<String>)> {
    let mut entries: Vec<(&str, &[u8])> = vec![(INDEX_NAME, b"{}")];
    entries.extend_from_slice(zip_entries);
    let zip = build_zip(e.tmp.path(), &entries);
    let files = files
        .into_iter()
        .map(|(path, file, provenance)| {
            let content = if file == "a.jar" { A } else { B };
            MrpackFile {
                path: path.into(),
                sha1: String::new(),
                sha512: sha512(content),
                downloads: vec![format!("{}/{file}", e.server.uri())],
                file_size: content.len() as u64,
                env: None,
                unverified: false,
                tolerant: false,
                provenance,
            }
        })
        .collect();
    let pack = MrpackIndex {
        name: "Mon Pack".into(),
        version_id: String::new(),
        minecraft: "1.20.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() },
        files,
    };
    let archive = open_zip(&zip)?;
    import_pack(
        pack,
        archive,
        &Layout::mrpack(),
        &e.instances,
        &e.store,
        &e.idx,
        &opts(),
        None,
        Arc::new(AtomicBool::new(cancel)),
    )
    .await
}

#[tokio::test]
async fn import_records_provenance_of_mod_jars() {
    let e = env().await;
    let files = vec![
        ("mods/a.jar", "a.jar", Some(prov("modrinth", "P7dR8mSH"))),
        ("mods/b.jar", "b.jar", None),
        // Hors mods/ : jamais de provenance, même si l'index en porte une.
        ("resourcepacks/a.zip", "a.jar", Some(prov("modrinth", "RPRPRPRP"))),
    ];
    let (inst, _) = import_with_provenance(&e, files, &[], false).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    let map = mods::read_provenance(&g);
    assert_eq!(map.len(), 1, "{map:?}");
    assert_eq!(map["a.jar"], prov("modrinth", "P7dR8mSH"));
    // Conséquence du ticket : la dépendance est vue comme installée, et seul ce projet.
    assert!(crate::browse::installed_project(&g, "modrinth", "P7dR8mSH"));
    assert!(!crate::browse::installed_project(&g, "modrinth", "RPRPRPRP"));
    assert_eq!(mods::files_of_project(&g, "modrinth", "P7dR8mSH"), vec!["a.jar".to_string()]);
}

#[tokio::test]
async fn import_without_any_provenance_writes_no_file() {
    let e = env().await;
    let (inst, _) = import_with_provenance(&e, vec![("mods/a.jar", "a.jar", None)], &[], false).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert!(mods::read_provenance(&g).is_empty());
    assert!(!g.parent().unwrap().join(".cubelink-mods.json").exists() && !g.join(".cubelink-mods.json").exists());
}

#[tokio::test]
async fn import_drops_provenance_of_jar_replaced_by_override() {
    let e = env().await;
    let files = vec![
        ("mods/a.jar", "a.jar", Some(prov("modrinth", "AAAAAAAA"))),
        ("mods/b.jar", "b.jar", Some(prov("modrinth", "BBBBBBBB"))),
    ];
    let (inst, _) =
        import_with_provenance(&e, files, &[("overrides/mods/a.jar", b"autre contenu")], false).await.unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    assert_eq!(std::fs::read(g.join("mods/a.jar")).unwrap(), b"autre contenu");
    let map = mods::read_provenance(&g);
    assert_eq!(map.keys().collect::<Vec<_>>(), vec!["b.jar"]);
}

#[tokio::test]
async fn cancelled_import_leaves_no_instance_nor_provenance() {
    let e = env().await;
    let r =
        import_with_provenance(&e, vec![("mods/a.jar", "a.jar", Some(prov("modrinth", "P7dR8mSH")))], &[], true).await;
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(e.instances.list().is_empty());
}

#[tokio::test]
async fn curseforge_import_records_project_id_without_network_lookup() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/files/0/1/ok.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/0/2/pack.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"rp".to_vec()))
        .mount(&e.server)
        .await;
    cf_redirect(&e, 9, 1, "/files/0/1/ok.jar").await;
    cf_redirect(&e, 10, 2, "/files/0/2/pack.zip").await;
    // Projet 11 : introuvable, donc manquant et sans provenance.
    Mock::given(method("GET"))
        .and(path("/api/v1/mods/11/files/3/download"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&e.server)
        .await;
    let manifest = cf_manifest(
        serde_json::json!([{"projectID": 9, "fileID": 1}, {"projectID": 10, "fileID": 2}, {"projectID": 11, "fileID": 3}]),
    );
    let pack = build_zip(e.tmp.path(), &[("manifest.json", &manifest)]);
    let r = run_cf(&e, &pack).await.unwrap();
    let g = e.instances.game_dir(&r.instance.id).unwrap();
    let map = mods::read_provenance(&g);
    assert_eq!(map.len(), 1, "{map:?}");
    assert_eq!(map["ok.jar"], prov("curseforge", "9"));
    assert!(crate::browse::installed_project(&g, "curseforge", "9"));
}

#[test]
fn detects_modrinth() {
    let tmp = tempfile::tempdir().unwrap();
    let idxj = index_json(serde_json::json!({"minecraft": "1.21.1"}), vec![]);
    let pack = build_zip(tmp.path(), &[(INDEX_NAME, &idxj)]);
    assert_eq!(detect(&pack).unwrap(), PackKind::Modrinth);
}
