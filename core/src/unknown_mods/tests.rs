use super::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(s: &MockServer) -> ModrinthClient {
    ModrinthClient::with_base_url(s.uri(), "cubelink/0.1 (test)")
}

fn mf(p: &str) -> ManifestFile {
    ManifestFile { path: p.into(), size: 1, sha256: "0".repeat(64), sha1: None, cf_fingerprint: None }
}

/// CurseForge sans clé : jamais interrogé.
fn nocf() -> CfApi {
    CfApi::with_base("http://127.0.0.1:1", "")
}

/// Faux CurseForge : (empreinte, sha1 publié).
fn cf_mock(known: &[(u32, String)]) -> Mock {
    let matches: Vec<_> = known
            .iter()
            .enumerate()
            .map(|(i, (fp, sha1))| {
                json!({"id": 100 + i, "file": {"id": 500 + i, "fileFingerprint": fp, "hashes": [{"value": sha1, "algo": 1}]}})
            })
            .collect();
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"exactMatches": matches}})))
}

#[tokio::test]
async fn curseforge_recognizes_what_modrinth_does_not() {
    let mr = MockServer::start().await;
    let cfs = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, hashes) = make_jars(d.path(), 3);
    // Modrinth : m0 seulement. CurseForge : m1. m2 : maison.
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes[..1])))
        .mount(&mr)
        .await;
    let fp1 = murmur2_fingerprint(&std::fs::read(d.path().join("mods/m1.jar")).unwrap());
    // m2 : empreinte forgée identique à celle d'un fichier CurseForge, mais sha1 différent -> reste inconnu.
    let fp2 = murmur2_fingerprint(&std::fs::read(d.path().join("mods/m2.jar")).unwrap());
    cf_mock(&[(fp1, hashes[1].to_uppercase()), (fp2, "f".repeat(40))]).expect(2).mount(&cfs).await;
    let cf = CfApi::with_base(cfs.uri(), "k");
    let r = find_unknown(&files, d.path(), &client(&mr), &cf).await.unwrap();
    assert_eq!(r.unknown, vec!["mods/m2.jar".to_string()]);
    assert!(r.known.iter().any(|k| k.path == "mods/m1.jar" && k.project_id == "curseforge:100"));
    assert_eq!(r.known.len(), 2);

    // Avant téléchargement : l'empreinte vient du manifeste ; Modrinth en panne -> CurseForge rattrape m1.
    let mr2 = MockServer::start().await;
    Mock::given(method("POST")).and(path("/version_files")).respond_with(ResponseTemplate::new(500)).mount(&mr2).await;
    let mfiles: Vec<ManifestFile> = (0..3)
        .map(|i| {
            let b = std::fs::read(d.path().join(format!("mods/m{i}.jar"))).unwrap();
            ManifestFile {
                sha1: Some(sha1_hex(&b)),
                cf_fingerprint: Some(murmur2_fingerprint(&b)),
                ..mf(&format!("mods/m{i}.jar"))
            }
        })
        .collect();
    let r = find_unknown_from_manifest(&mfiles, &client(&mr2), &cf).await;
    assert_eq!(r.known.len(), 1);
    assert_eq!(r.unchecked, vec!["mods/m0.jar".to_string(), "mods/m2.jar".to_string()]);
}

#[tokio::test]
async fn curseforge_down_keeps_unknown_unknown() {
    let mr = MockServer::start().await;
    let cfs = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, _) = make_jars(d.path(), 1);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&mr)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/fingerprints/432"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&cfs)
        .await;
    let r = find_unknown(&files, d.path(), &client(&mr), &CfApi::with_base(cfs.uri(), "k")).await.unwrap();
    assert_eq!(r.unknown, vec!["mods/m0.jar".to_string()]);
    assert!(r.unchecked.is_empty());
}

#[tokio::test]
async fn from_manifest_ninety_known_one_homemade_and_no_sha1_unchecked() {
    let s = MockServer::start().await;
    let hashes: Vec<String> = (0..91).map(|i| format!("{i:040x}")).collect();
    let mut files: Vec<ManifestFile> = hashes
        .iter()
        .enumerate()
        .map(|(i, h)| ManifestFile { sha1: Some(h.clone()), ..mf(&format!("mods/m{i}.jar")) })
        .collect();
    files.push(mf("mods/nosha1.jar"));
    files.push(mf("config/x.toml"));
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes[..90])))
        .mount(&s)
        .await;
    let r = find_unknown_from_manifest(&files, &client(&s), &nocf()).await;
    assert_eq!(r.known.len(), 90);
    assert_eq!(r.unknown, vec!["mods/m90.jar".to_string()]);
    assert_eq!(r.unchecked, vec!["mods/nosha1.jar".to_string()]);
}

#[tokio::test]
async fn from_manifest_network_failure_is_unchecked() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).and(path("/version_files")).respond_with(ResponseTemplate::new(500)).mount(&s).await;
    let f = ManifestFile { sha1: Some("a".repeat(40)), ..mf("mods/a.jar") };
    let r = find_unknown_from_manifest(&[f], &client(&s), &nocf()).await;
    assert_eq!(r.unchecked, vec!["mods/a.jar".to_string()]);
    assert!(r.unknown.is_empty());
}

#[test]
fn verify_sha1_file_detects_mismatch() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a");
    std::fs::write(&p, b"abc").unwrap();
    verify_sha1_file(&p, "a9993e364706816aba3e25717850c26c9cd0d89d").unwrap();
    assert!(matches!(verify_sha1_file(&p, &"0".repeat(40)), Err(Error::Integrity { .. })));
}

fn version(id: &str) -> serde_json::Value {
    json!({"id": id, "project_id": format!("p-{id}"), "version_number": "1", "game_versions": [],
               "loaders": [], "files": [], "dependencies": []})
}

/// Écrit n jars et renvoie (manifeste, sha1 de chacun).
fn make_jars(dir: &Path, n: usize) -> (Vec<ManifestFile>, Vec<String>) {
    std::fs::create_dir_all(dir.join("mods")).unwrap();
    let mut files = Vec::new();
    let mut hashes = Vec::new();
    for i in 0..n {
        let rel = format!("mods/m{i}.jar");
        std::fs::write(dir.join(&rel), format!("contenu {i}")).unwrap();
        hashes.push(sha1_file(&dir.join(&rel)).unwrap());
        files.push(mf(&rel));
    }
    (files, hashes)
}

fn body_for(hashes: &[String]) -> serde_json::Map<String, serde_json::Value> {
    hashes.iter().enumerate().map(|(i, h)| (h.clone(), version(&format!("v{i}")))).collect()
}

#[test]
fn sha1_streaming_vectors() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a");
    std::fs::write(&p, b"abc").unwrap();
    assert_eq!(sha1_file(&p).unwrap(), "a9993e364706816aba3e25717850c26c9cd0d89d");
    std::fs::write(&p, vec![b'a'; 1_000_000]).unwrap();
    assert_eq!(sha1_file(&p).unwrap(), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    std::fs::write(&p, b"").unwrap();
    assert_eq!(sha1_file(&p).unwrap(), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
}

#[test]
fn classify_pure() {
    let v: Version = serde_json::from_value(version("v1")).unwrap();
    let map = HashMap::from([("AA".to_string(), v)]);
    let files = vec![("mods/a.jar".to_string(), "aa".to_string()), ("mods/b.jar".to_string(), "bb".to_string())];
    let (k, u) = classify(&files, &map);
    assert_eq!(k, vec![KnownMod { path: "mods/a.jar".into(), project_id: "p-v1".into(), version_id: "v1".into() }]);
    assert_eq!(u, vec!["mods/b.jar".to_string()]);
}

#[tokio::test]
async fn ninety_known_one_homemade() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, hashes) = make_jars(d.path(), 91);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes[..90])))
        .mount(&s)
        .await;
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.known.len(), 90);
    assert_eq!(r.unknown, vec!["mods/m90.jar".to_string()]);
    assert!(r.unchecked.is_empty());
    assert!(describe(&r).contains("intégrité vérifiée ≠ sécurité garantie"));
}

#[tokio::test]
async fn partial_batch_error_is_unchecked() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, hashes) = make_jars(d.path(), 150);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes[..100])))
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("POST")).and(path("/version_files")).respond_with(ResponseTemplate::new(500)).mount(&s).await;
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.known.len(), 100);
    assert_eq!(r.unchecked.len(), 50);
    assert!(r.unknown.is_empty());
}

#[tokio::test]
async fn rate_limit_retries_then_succeeds() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, hashes) = make_jars(d.path(), 1);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .up_to_n_times(1)
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes)))
        .mount(&s)
        .await;
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.known.len(), 1);
}

#[tokio::test]
async fn rate_limit_persistent_is_unchecked() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, _) = make_jars(d.path(), 2);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .mount(&s)
        .await;
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.unchecked.len(), 2);
    assert!(r.unknown.is_empty() && r.known.is_empty());
}

#[tokio::test]
async fn missing_jar_and_non_mods_ignored() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let files = vec![mf("mods/absent.jar"), mf("config/x.toml"), mf("resourcepacks/p.zip"), mf("mods/readme.txt")];
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.unchecked, vec!["mods/absent.jar".to_string()]);
    assert!(r.known.is_empty() && r.unknown.is_empty());
}

#[tokio::test]
async fn empty_manifest() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let r = find_unknown(&[], d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r, UnknownReport::default());
}

#[tokio::test]
async fn multiple_batches() {
    let s = MockServer::start().await;
    let d = tempfile::tempdir().unwrap();
    let (files, hashes) = make_jars(d.path(), 205);
    Mock::given(method("POST"))
        .and(path("/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body_for(&hashes)))
        .expect(3)
        .mount(&s)
        .await;
    let r = find_unknown(&files, d.path(), &client(&s), &nocf()).await.unwrap();
    assert_eq!(r.known.len(), 205);
}

#[test]
fn pause_is_bounded() {
    assert_eq!(pause_secs("Modrinth limite le débit (HTTP 429) : réessayer dans 17 s"), 17);
    assert_eq!(pause_secs("réessayer dans 9999 s"), MAX_PAUSE_SECS);
    assert_eq!(pause_secs("délai d'attente inconnu"), DEFAULT_PAUSE_SECS);
}
