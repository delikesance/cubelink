use super::*;
use crate::mojang::versions::VersionJson;
use serde_json::json;
use std::cell::RefCell;
use std::io::Write;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (n, d) in files {
        w.start_file(*n, opts).unwrap();
        w.write_all(d).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn era_by_version() {
    assert_eq!(era_for("1.7.10"), Era::Legacy);
    assert_eq!(era_for("1.12.2"), Era::Legacy);
    assert_eq!(era_for("1.13"), Era::Modern);
    assert_eq!(era_for("1.20.1"), Era::Modern);
    assert_eq!(era_for("1.21.1"), Era::Modern);
    assert_eq!(era_for("n'importe quoi"), Era::Modern);
}

const XML: &str = "<metadata><groupId>net.minecraftforge</groupId><artifactId>forge</artifactId><versioning>\
        <latest>1.21.1-52.0.1</latest><versions>\
        <version>1.7.10-10.13.4.1614-1.7.10</version><version>1.7.10-10.13.4.1614</version>\
        <version>1.20.1-47.2.0</version><version>1.20.1-47.10.0</version><version>1.20.1-47.3.0</version>\
        <version>1.20.1-47.4.0-beta</version><version>1.21.1-52.0.1</version></versions></versioning></metadata>";

#[test]
fn parses_and_sorts_metadata() {
    let all = parse_maven_metadata(XML);
    assert_eq!(all.len(), 7);
    let v = filter_versions(&all, "1.20.1").unwrap();
    let names: Vec<&str> = v.iter().map(|x| x.version.as_str()).collect();
    assert_eq!(names, ["47.10.0", "47.4.0-beta", "47.3.0", "47.2.0"]);
    assert!(!v[1].stable && v[0].stable);
    assert_eq!(filter_versions(&all, "1.7.10").unwrap().len(), 2);
    assert!(filter_versions(&all, "../x").is_err());
}

#[test]
fn parses_promotions() {
    let p = Promotions::parse(
            br#"{"homepage":"x","promos":{"1.20.1-latest":"47.3.0","1.20.1-recommended":"47.2.0","1.7.10-latest":"10.13.4.1614"}}"#,
        )
        .unwrap();
    assert_eq!(p.recommended("1.20.1"), Some("47.2.0"));
    assert_eq!(p.latest("1.20.1"), Some("47.3.0"));
    assert_eq!(p.recommended("1.7.10"), None);
    assert!(Promotions::parse(b"nope").is_err());
}

#[tokio::test]
async fn client_lists_and_recommends() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/net/minecraftforge/forge/maven-metadata.xml"))
        .respond_with(ResponseTemplate::new(200).set_body_string(XML))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/net/minecraftforge/forge/promotions_slim.json"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"promos": {"1.20.1-recommended": "47.2.0", "1.20.1-latest": "47.3.0"}})),
        )
        .mount(&s)
        .await;
    let c = ForgeClient::with_urls(format!("{}/", s.uri()), s.uri());
    assert_eq!(c.list_versions("1.20.1").await.unwrap().len(), 4);
    assert_eq!(c.recommended("1.20.1").await.unwrap(), "47.2.0");
    assert_eq!(c.latest("1.20.1").await.unwrap(), "47.3.0");
    assert!(matches!(c.recommended("1.19.2").await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn downloads_installer_with_sha1_and_legacy_fallback() {
    let body = b"fake-installer".to_vec();
    let s = MockServer::start().await;
    // Ancienne ère : seul `<mc>-<v>-<mc>` existe.
    let base = "/net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10-installer.jar";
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
    let dest = tmp.path().join("dl/i.jar");
    let c = ForgeClient::with_urls(s.uri(), s.uri());
    c.download_installer("1.7.10", "10.13.4.1614", &dest).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);

    let s2 = MockServer::start().await;
    let base2 = "/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar";
    Mock::given(method("GET"))
        .and(path(base2))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&s2)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("{base2}.sha1")))
        .respond_with(ResponseTemplate::new(200).set_body_string("0".repeat(40)))
        .mount(&s2)
        .await;
    let bad = tmp.path().join("bad.jar");
    let err =
        ForgeClient::with_urls(s2.uri(), s2.uri()).download_installer("1.20.1", "47.2.0", &bad).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
    assert!(!bad.exists());
    assert!(matches!(c.download_installer("1.20.1", "../x", &bad).await, Err(Error::Invalid(_))));
    assert!(matches!(c.download_installer("1.20.1", "47.9.9", &bad).await, Err(Error::NotFound(_))));
}

const OUT: &[u8] = b"patched-forge";

fn modern_jar(dir: &Path) -> PathBuf {
    let jar = dir.join("modern.jar");
    let profile = json!({
        "version": "1.20.1-forge-47.2.0", "json": "/version.json", "minecraft": "1.20.1",
        "data": {
            "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
            "PATCHED": {"client": "[net.minecraftforge:forge:1.20.1-47.2.0:client]", "server": "[x:y:1]"}
        },
        "processors": [
            {"sides": ["server"], "jar": "a:server:1", "args": []},
            {"jar": "net.minecraftforge:binarypatcher:1.1.1", "classpath": ["org.ow2.asm:asm:9.7"],
             "args": ["--clean", "{MINECRAFT_JAR}", "--output", "{PATCHED}", "--apply", "{BINPATCH}"],
             "outputs": {"{PATCHED}": format!("'{}'", sha1_hex(OUT))}}
        ],
        "libraries": [{"name": "org.ow2.asm:asm:9.7"}]
    });
    let version = json!({"id": "1.20.1-forge-47.2.0", "inheritsFrom": "1.20.1",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": {"game": ["--fml.forgeVersion", "47.2.0"], "jvm": ["-DX=1"]},
            "libraries": [{"name": "net.minecraftforge:forge:1.20.1-47.2.0"}]});
    make_zip(
        &jar,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("version.json", version.to_string().as_bytes()),
            ("data/client.lzma", b"binpatch"),
        ],
    );
    jar
}

fn legacy_jar(dir: &Path) -> PathBuf {
    let jar = dir.join("legacy.jar");
    let profile = json!({
        "install": {"profileName": "Forge", "target": "1.7.10-Forge10.13.4.1614-1.7.10",
            "path": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10",
            "filePath": "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar", "minecraft": "1.7.10"},
        "versionInfo": {"id": "1.7.10-Forge10.13.4.1614-1.7.10", "mainClass": "net.minecraft.launchwrapper.Launch",
            "minecraftArguments": "--username ${auth_player_name} --tweakClass cpw.mods.fml.common.launcher.FMLTweaker",
            "libraries": [{"name": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"},
                          {"name": "net.minecraft:launchwrapper:1.12"}]}
    });
    make_zip(
        &jar,
        &[
            ("install_profile.json", profile.to_string().as_bytes()),
            ("forge-1.7.10-10.13.4.1614-1.7.10-universal.jar", b"universal-bytes"),
        ],
    );
    jar
}

fn ctx(dir: &Path) -> ProcessContext {
    ProcessContext {
        libs_dir: dir.join("libraries"),
        minecraft_jar: dir.join("mc/1.20.1.jar"),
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

fn patched(c: &ProcessContext) -> PathBuf {
    c.libs_dir.join("net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-client.jar")
}

#[test]
fn parses_modern_installer() {
    let tmp = tempfile::tempdir().unwrap();
    let i = parse_installer(&modern_jar(tmp.path())).unwrap();
    assert_eq!(i.era, Era::Modern);
    assert!(i.universal.is_none());
    assert_eq!(i.profile.id, "1.20.1-forge-47.2.0");
    assert_eq!(i.profile.minecraft, "1.20.1");
    assert_eq!(i.profile.processors.len(), 2);
}

#[test]
fn parses_legacy_installer() {
    let tmp = tempfile::tempdir().unwrap();
    let i = parse_installer(&legacy_jar(tmp.path())).unwrap();
    assert_eq!(i.era, Era::Legacy);
    assert_eq!(i.profile.id, "1.7.10-Forge10.13.4.1614-1.7.10");
    assert_eq!(i.profile.minecraft, "1.7.10");
    assert!(i.profile.processors.is_empty());
    assert_eq!(i.profile.libraries.len(), 2);
    assert_eq!(i.universal.as_ref().unwrap().entry, "forge-1.7.10-10.13.4.1614-1.7.10-universal.jar");
}

#[tokio::test]
async fn installs_legacy_without_processors() {
    let tmp = tempfile::tempdir().unwrap();
    let i = parse_installer(&legacy_jar(tmp.path())).unwrap();
    let c = ctx(tmp.path());
    let fake = Fake { calls: RefCell::new(vec![]), write: None, fail: true };
    let vers = tmp.path().join("versions");
    let done = install(&i, &c, &vers, &fake).await.unwrap();
    assert!(fake.calls.borrow().is_empty());
    assert_eq!(done.json_path, vers.join("1.7.10-Forge10.13.4.1614-1.7.10/1.7.10-Forge10.13.4.1614-1.7.10.json"));
    let uni =
        c.libs_dir.join("net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10.jar");
    assert_eq!(std::fs::read(uni).unwrap(), b"universal-bytes");

    let vanilla: VersionJson = serde_json::from_value(json!({
        "id": "1.7.10", "mainClass": "net.minecraft.client.main.Main", "minecraftArguments": "--vanilla",
        "assetIndex": {"id":"1.7.10","url":"u","sha1":"aa","size":1},
        "downloads": {"client": {"url":"u","sha1":"bb","size":2}},
        "libraries": [{"name":"com.google:guava:31"}]
    }))
    .unwrap();
    let m = merge_with_vanilla(&vanilla, &i);
    assert_eq!(m.main_class, "net.minecraft.launchwrapper.Launch");
    assert!(m.minecraft_arguments.unwrap().contains("FMLTweaker"));
    assert_eq!(m.libraries.len(), 3);
}

#[tokio::test]
async fn installs_modern_with_processors() {
    let tmp = tempfile::tempdir().unwrap();
    let i = parse_installer(&modern_jar(tmp.path())).unwrap();
    let c = ctx(tmp.path());
    // La library de l'installeur n'a ni url ni sha1 : on la pré-installe (sinon extraction depuis maven/).
    let asm = c.libs_dir.join("org/ow2/asm/asm/9.7/asm-9.7.jar");
    std::fs::create_dir_all(asm.parent().unwrap()).unwrap();
    std::fs::write(&asm, b"asm").unwrap();
    let fake = Fake { calls: RefCell::new(vec![]), write: Some((patched(&c), OUT.to_vec())), fail: false };
    let vers = tmp.path().join("versions");
    let done = install(&i, &c, &vers, &fake).await.unwrap();
    assert!(done.json_path.exists());
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].args[3], patched(&c).to_string_lossy());
}

#[tokio::test]
async fn runner_failure_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let i = parse_installer(&modern_jar(tmp.path())).unwrap();
    let c = ctx(tmp.path());
    let asm = c.libs_dir.join("org/ow2/asm/asm/9.7/asm-9.7.jar");
    std::fs::create_dir_all(asm.parent().unwrap()).unwrap();
    std::fs::write(&asm, b"asm").unwrap();
    let fake = Fake { calls: RefCell::new(vec![]), write: None, fail: true };
    let err = install(&i, &c, &tmp.path().join("v"), &fake).await.unwrap_err();
    assert!(err.to_string().contains("exit code 1"), "{err}");
    // Sortie au mauvais hash : Integrity.
    let bad = Fake { calls: RefCell::new(vec![]), write: Some((patched(&c), b"autre".to_vec())), fail: false };
    let err = install(&i, &c, &tmp.path().join("v"), &bad).await.unwrap_err();
    assert!(matches!(err, Error::Integrity { .. }), "{err:?}");
}

#[test]
fn malicious_zips_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let evil = tmp.path().join("evil.jar");
    make_zip(&evil, &[("install_profile.json", b"{}"), ("../evil.txt", b"x")]);
    assert!(matches!(parse_installer(&evil), Err(Error::Invalid(_))));
    let garbage = tmp.path().join("g.jar");
    std::fs::write(&garbage, b"pas un zip").unwrap();
    assert!(matches!(parse_installer(&garbage), Err(Error::Invalid(_))));
    // id ancienne ère avec `..`, et filePath hors de l'archive.
    let bad_id = tmp.path().join("id.jar");
    let p = json!({"install": {"path": "a:b:1", "filePath": "x.jar"}, "versionInfo": {"id": "../x"}});
    make_zip(&bad_id, &[("install_profile.json", p.to_string().as_bytes())]);
    assert!(matches!(parse_installer(&bad_id), Err(Error::Invalid(_))));
    let bad_path = tmp.path().join("fp.jar");
    let p = json!({"install": {"path": "a:b:1", "filePath": "../x.jar"}, "versionInfo": {"id": "ok"}});
    make_zip(&bad_path, &[("install_profile.json", p.to_string().as_bytes())]);
    assert!(matches!(parse_installer(&bad_path), Err(Error::Invalid(_))));
}

#[test]
fn oversized_json_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let jar = tmp.path().join("big.jar");
    let big = vec![b' '; (MAX_JSON_BYTES + 1) as usize];
    make_zip(&jar, &[("install_profile.json", &big)]);
    assert!(matches!(parse_installer(&jar), Err(Error::Invalid(_))));
}
