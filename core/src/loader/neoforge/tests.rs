use super::*;
use crate::mojang::versions::VersionJson;
use serde_json::json;
use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn names(v: &[LoaderVersion]) -> Vec<&str> {
    v.iter().map(|x| x.version.as_str()).collect()
}

fn all() -> Vec<String> {
    ["21.0.5", "21.1.1", "21.1.77", "21.1.100", "21.1.200-beta", "21.10.5", "20.4.2", "21.1.9"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[test]
fn prefix_rules() {
    assert_eq!(version_prefix("1.21.1").unwrap(), "21.1.");
    assert_eq!(version_prefix("1.20.4").unwrap(), "20.4.");
    assert_eq!(version_prefix("1.21").unwrap(), "21.0.");
    assert!(matches!(version_prefix("abc"), Err(Error::Invalid(_))));
    assert!(matches!(version_prefix("2.1.1"), Err(Error::Invalid(_))));
}

#[test]
fn filters_and_sorts_versions() {
    let v = filter_versions(&all(), "1.21.1").unwrap();
    assert_eq!(names(&v), ["21.1.200-beta", "21.1.100", "21.1.77", "21.1.9", "21.1.1"]);
    assert!(!v[0].stable && v[1].stable);
    assert_eq!(names(&filter_versions(&all(), "1.21").unwrap()), ["21.0.5"]);
}

#[tokio::test]
async fn lists_versions_and_latest_stable() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/maven/versions/releases/net/neoforged/neoforge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"isSnapshot": false, "versions": all()})))
        .mount(&s)
        .await;
    let c = NeoForgeClient::with_maven_url(format!("{}/", s.uri()));
    assert_eq!(c.latest_stable("1.21.1").await.unwrap(), "21.1.100");
    assert_eq!(c.list_versions("1.21.1").await.unwrap().len(), 5);
    assert!(matches!(c.latest_stable("1.19.2").await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn downloads_installer_with_sha1_check() {
    let s = MockServer::start().await;
    let body = b"fake-installer".to_vec();
    let base = "/releases/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar";
    Mock::given(method("GET"))
        .and(path(base))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}.sha1")))
        .respond_with(ResponseTemplate::new(200).set_body_string(sha1_hex(&body)))
        .mount(&s)
        .await;
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dl/installer.jar");
    let c = NeoForgeClient::with_maven_url(s.uri());
    c.download_installer("21.1.77", &dest).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);

    // Hash publié différent : rejet, rien d'écrit.
    let s2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(base))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&s2)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}.sha1")))
        .respond_with(ResponseTemplate::new(200).set_body_string("0".repeat(40)))
        .mount(&s2)
        .await;
    let dest2 = tmp.path().join("bad.jar");
    let err = NeoForgeClient::with_maven_url(s2.uri()).download_installer("21.1.77", &dest2).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert!(!dest2.exists());
    assert!(matches!(c.download_installer("../x", &dest2).await, Err(Error::Invalid(_))));
}

fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (n, d) in files {
        w.start_file(*n, opts).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap();
}

const OUT_BYTES: &[u8] = b"patched-client";

fn profile_json() -> Value {
    json!({
        "version": "neoforge-21.1.77",
        "json": "/version.json",
        "minecraft": "1.21.1",
        "data": {
            "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
            "MAPPINGS": {"client": "[net.minecraft:client:1.21.1:mappings@txt]", "server": "[x:y:1]"},
            "PATCHED": {"client": "[net.neoforged:neoforge:21.1.77:client]", "server": "[x:y:2]"},
            "NAME": {"client": "'literal'", "server": "'s'"}
        },
        "processors": [
            {"sides": ["server"], "jar": "a:server-only:1", "args": []},
            {
                "sides": ["client"],
                "jar": "net.neoforged.installertools:installertools:2.1.2",
                "classpath": ["org.ow2.asm:asm:9.7"],
                "args": ["--task", "PATCH", "--side", "{SIDE}", "--patch", "{BINPATCH}", "--maps", "{MAPPINGS}", "--name", "{NAME}",
                         "--out", "{PATCHED}", "--lib", "[org.ow2.asm:asm:9.7]", "--mc", "{MINECRAFT_JAR}"],
                "outputs": {"{PATCHED}": format!("'{}'", sha1_hex(OUT_BYTES))}
            }
        ],
        "libraries": [{"name": "org.ow2.asm:asm:9.7"}]
    })
}

fn installer(dir: &Path) -> InstallerProfile {
    let jar = dir.join("installer.jar");
    let version = json!({"id": "neoforge-21.1.77", "inheritsFrom": "1.21.1", "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {"game": ["--fml.neoForgeVersion", "21.1.77"], "jvm": ["-DX=1"]},
            "libraries": [{"name": "net.neoforged:neoforge:21.1.77"}]});
    make_zip(
        &jar,
        &[
            ("install_profile.json", profile_json().to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            ("data/client.lzma", b"binpatch"),
        ],
    );
    parse_installer(&jar).unwrap()
}

fn ctx(dir: &Path) -> ProcessContext {
    ProcessContext {
        libs_dir: dir.join("libraries"),
        minecraft_jar: dir.join("mc/1.21.1.jar"),
        root: dir.to_path_buf(),
        work_dir: dir.join("work"),
    }
}

struct Fake {
    calls: RefCell<Vec<ProcessSpec>>,
    write: Option<(PathBuf, Vec<u8>)>,
    fail: bool,
}

impl ProcessRunner for Fake {
    fn run(&self, spec: &ProcessSpec) -> Result<()> {
        self.calls.borrow_mut().push(spec.clone());
        if self.fail {
            return Err(Error::Other("exit code 1".into()));
        }
        if let Some((p, d)) = &self.write {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, d).unwrap();
        }
        Ok(())
    }
}

fn patched_path(c: &ProcessContext) -> PathBuf {
    c.libs_dir.join("net/neoforged/neoforge/21.1.77/neoforge-21.1.77-client.jar")
}

#[test]
fn parses_installer_in_memory() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    assert_eq!(p.id, "neoforge-21.1.77");
    assert_eq!(p.minecraft, "1.21.1");
    assert_eq!(p.processors.len(), 2);
    assert!(!p.processors[0].runs_on_client());
    assert!(p.processors[1].runs_on_client());
    assert_eq!(p.data["BINPATCH"].client, "/data/client.lzma");
    assert_eq!(p.read_installer_entry("data/client.lzma").unwrap(), b"binpatch");
}

#[test]
fn substitutes_variables_and_runs_client_processor() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    let c = ctx(tmp.path());
    let fake = Fake { calls: RefCell::new(vec![]), write: Some((patched_path(&c), OUT_BYTES.to_vec())), fail: false };
    let r = run_processors(&p, &c, &fake).unwrap();
    assert_eq!(r, ProcessReport { ran: 1, skipped: 0 });
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 1, "le processeur serveur n'est pas lancé");
    let a = &calls[0].args;
    let s = |x: PathBuf| x.to_string_lossy().into_owned();
    assert_eq!(a[3], "client");
    assert_eq!(a[5], s(c.work_dir.join("data").join("data/client.lzma")));
    assert_eq!(a[7], s(c.libs_dir.join("net/minecraft/client/1.21.1/client-1.21.1-mappings.txt")));
    assert_eq!(a[9], "literal");
    assert_eq!(a[11], s(patched_path(&c)));
    assert_eq!(a[13], s(c.libs_dir.join("org/ow2/asm/asm/9.7/asm-9.7.jar")));
    assert_eq!(a[15], s(c.minecraft_jar.clone()));
    assert_eq!(calls[0].classpath, vec![c.libs_dir.join("org/ow2/asm/asm/9.7/asm-9.7.jar")]);
    assert_eq!(std::fs::read(c.work_dir.join("data/data/client.lzma")).unwrap(), b"binpatch");
}

#[test]
fn skips_processor_when_outputs_valid() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    let c = ctx(tmp.path());
    std::fs::create_dir_all(patched_path(&c).parent().unwrap()).unwrap();
    std::fs::write(patched_path(&c), OUT_BYTES).unwrap();
    let fake = Fake { calls: RefCell::new(vec![]), write: None, fail: true };
    let r = run_processors(&p, &c, &fake).unwrap();
    assert_eq!(r, ProcessReport { ran: 0, skipped: 1 });
    assert!(fake.calls.borrow().is_empty());
}

#[test]
fn invalid_output_is_integrity_error() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    let c = ctx(tmp.path());
    let fake = Fake { calls: RefCell::new(vec![]), write: Some((patched_path(&c), b"autre".to_vec())), fail: false };
    let err = run_processors(&p, &c, &fake).unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
}

#[test]
fn missing_output_and_runner_failure_are_clear_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    let c = ctx(tmp.path());
    let none = Fake { calls: RefCell::new(vec![]), write: None, fail: false };
    let err = run_processors(&p, &c, &none).unwrap_err();
    assert!(err.to_string().contains("sortie manquante"), "{err}");
    let bad = Fake { calls: RefCell::new(vec![]), write: None, fail: true };
    let err = run_processors(&p, &c, &bad).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("installertools") && msg.contains("exit code 1"), "{msg}");
}

#[test]
fn unknown_variable_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = installer(tmp.path());
    p.processors[1].args.push("{NOPE}".into());
    let c = ctx(tmp.path());
    let fake = Fake { calls: RefCell::new(vec![]), write: None, fail: false };
    assert!(matches!(run_processors(&p, &c, &fake), Err(Error::Invalid(_))));
}

#[test]
fn malicious_zip_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let jar = tmp.path().join("evil.jar");
    make_zip(&jar, &[("install_profile.json", b"{}"), ("version.json", b"{}"), ("../evil.txt", b"x")]);
    assert!(matches!(parse_installer(&jar), Err(Error::Invalid(_))));
    let garbage = tmp.path().join("garbage.jar");
    std::fs::write(&garbage, b"pas un zip").unwrap();
    assert!(matches!(parse_installer(&garbage), Err(Error::Invalid(_))));
}

#[test]
fn oversized_entry_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let jar = tmp.path().join("big.jar");
    let big = vec![b' '; (MAX_JSON_BYTES + 1) as usize];
    make_zip(&jar, &[("install_profile.json", &big), ("version.json", b"{}")]);
    assert!(matches!(parse_installer(&jar), Err(Error::Invalid(_))));
}

#[tokio::test]
async fn writes_version_json_and_merges() {
    let tmp = tempfile::tempdir().unwrap();
    let p = installer(tmp.path());
    let vers = tmp.path().join("versions");
    let inst = write_version_json(&p, &vers).await.unwrap();
    assert_eq!(inst.json_path, vers.join("neoforge-21.1.77/neoforge-21.1.77.json"));
    let back: Value = serde_json::from_slice(&std::fs::read(&inst.json_path).unwrap()).unwrap();
    assert_eq!(back["mainClass"], "cpw.mods.bootstraplauncher.BootstrapLauncher");
    assert!(!inst.json_path.with_extension("json.tmp").exists());

    let vanilla: VersionJson = serde_json::from_value(json!({
        "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main",
        "assetIndex": {"id":"17","url":"u","sha1":"aa","size":1},
        "downloads": {"client": {"url":"u","sha1":"bb","size":2}},
        "libraries": [{"name":"com.google:guava:31"}],
        "arguments": {"game": ["--demo"], "jvm": ["-Xss1M"]}
    }))
    .unwrap();
    let m = merge_with_vanilla(&vanilla, &p);
    assert_eq!(m.id, "neoforge-21.1.77");
    assert_eq!(m.inherits_from, "1.21.1");
    assert_eq!(m.libraries.len(), 2);
    assert_eq!(m.jvm_args, vec![json!("-Xss1M"), json!("-DX=1")]);
}

#[tokio::test]
async fn installs_library_embedded_in_installer() {
    let tmp = tempfile::tempdir().unwrap();
    let jar = tmp.path().join("i.jar");
    let lib = b"embedded-jar";
    let prof = json!({"version": "v", "libraries": [{"name": "a:b:1", "downloads": {"artifact": {
            "path": "a/b/1/b-1.jar", "url": "", "sha1": sha1_hex(lib)}}}]});
    make_zip(
        &jar,
        &[
            ("install_profile.json", prof.to_string().as_bytes()),
            ("version.json", br#"{"id":"v"}"#),
            ("maven/a/b/1/b-1.jar", lib),
        ],
    );
    let p = parse_installer(&jar).unwrap();
    let libs = tmp.path().join("libs");
    NeoForgeClient::new().install_libraries(&p, &libs).await.unwrap();
    assert_eq!(std::fs::read(libs.join("a/b/1/b-1.jar")).unwrap(), lib);
}
