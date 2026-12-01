use super::*;
use std::io::Cursor;
use std::io::Write;
use std::path::Path;

pub fn zip_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, b) in files {
        w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b).unwrap();
    }
    w.finish().unwrap().into_inner()
}

pub fn jar(dir: &Path, name: &str, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, zip_bytes(files)).unwrap();
    p
}

#[test]
fn fabric_complet() {
    let d = tempfile::tempdir().unwrap();
    let j = jar(
        d.path(),
        "a.jar",
        &[(
            "fabric.mod.json",
            br#"{"id":"a","version":"1.2","name":"Alpha","provides":["a-old",{"id":"a2","version":"3"}],
              "depends":{"fabricloader":">=0.15","flywheel":["1.0","2.0"]},"breaks":{"b":"*"},"conflicts":{"c":"<2"}}"#,
        )],
    );
    let m = jar_meta(&j).unwrap();
    assert!(m.has_fabric);
    let a = &m.mods[0];
    assert_eq!((a.id.as_str(), a.name.as_deref(), a.version.as_deref()), ("a", Some("Alpha"), Some("1.2")));
    assert_eq!(a.provides, vec![("a-old".to_string(), None), ("a2".to_string(), Some("3".to_string()))]);
    let fly = a.deps.iter().find(|d| d.id == "flywheel").unwrap();
    assert_eq!(fly.range, "1.0 || 2.0");
    assert_eq!(a.deps.iter().find(|d| d.id == "b").unwrap().kind, DepKind::Breaks);
    assert_eq!(a.deps.iter().find(|d| d.id == "c").unwrap().kind, DepKind::Conflicts);
}

#[test]
fn quilt() {
    let d = tempfile::tempdir().unwrap();
    let j = jar(
        d.path(),
        "q.jar",
        &[(
            "quilt.mod.json",
            br#"{"quilt_loader":{"id":"q","version":"1.0","metadata":{"name":"Quilty"},
            "depends":["plain",{"id":"x","versions":">=2"},{"id":"opt","optional":true}],"breaks":[{"id":"bad","versions":"*"}]}}"#,
        )],
    );
    let m = jar_meta(&j).unwrap();
    let q = &m.mods[0];
    assert_eq!(q.name.as_deref(), Some("Quilty"));
    let ids: Vec<_> = q.deps.iter().map(|d| (d.id.as_str(), d.kind)).collect();
    assert_eq!(ids, vec![("plain", DepKind::Required), ("x", DepKind::Required), ("bad", DepKind::Breaks)]);
}

#[test]
fn neoforge_plusieurs_mods_et_version_du_manifest() {
    let d = tempfile::tempdir().unwrap();
    let toml = br#"
modLoader="javafml"
[[mods]]
modId="one"
version="${file.jarVersion}"
displayName="One"
[[mods]]
modId="two"
version="${other}"
[[dependencies.one]]
modId="neoforge"
type="required"
versionRange="[21,)"
side="BOTH"
[[dependencies.one]]
modId="flywheel"
versionRange="[1.0,)"
[[dependencies.one]]
modId="opt"
type="optional"
[[dependencies.one]]
modId="bad"
type="incompatible"
[[dependencies.one]]
modId="meh"
type="discouraged"
"#;
    let j = jar(
        d.path(),
        "n.jar",
        &[
            ("META-INF/neoforge.mods.toml", toml),
            ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\nImplementation-Version: 4.5.6\r\n"),
        ],
    );
    let m = jar_meta(&j).unwrap();
    assert!(m.has_neoforge && !m.has_forge);
    assert_eq!(m.mods.len(), 2);
    assert_eq!(m.mods[0].version.as_deref(), Some("4.5.6"));
    assert_eq!(m.mods[1].version, None);
    let kinds: Vec<_> = m.mods[0].deps.iter().map(|d| (d.id.as_str(), d.kind)).collect();
    assert_eq!(
        kinds,
        vec![
            ("neoforge", DepKind::Required),
            ("flywheel", DepKind::Required),
            ("bad", DepKind::Incompatible),
            ("meh", DepKind::Conflicts)
        ]
    );
}

#[test]
fn forge_mandatory_et_mcmod() {
    let d = tempfile::tempdir().unwrap();
    let toml = b"[[mods]]\nmodId=\"f\"\n[[dependencies.f]]\nmodId=\"a\"\nmandatory=true\nversionRange=\"[1,)\"\n[[dependencies.f]]\nmodId=\"b\"\nmandatory=false\n";
    let j = jar(d.path(), "f.jar", &[("META-INF/mods.toml", toml)]);
    let m = jar_meta(&j).unwrap();
    assert!(m.has_forge);
    assert_eq!(m.mods[0].deps.len(), 1);
    let o = jar(d.path(), "o.jar", &[("mcmod.info", br#"[{"modid":"old","name":"Old","version":"1"}]"#)]);
    let m = jar_meta(&o).unwrap();
    assert!(m.has_legacy);
    assert_eq!(m.mods[0].kind, LoaderKind::Legacy);
    assert!(m.mods[0].deps.is_empty());
}

#[test]
fn jars_imbriques_fabric_deux_niveaux() {
    let d = tempfile::tempdir().unwrap();
    let leaf = zip_bytes(&[("fabric.mod.json", br#"{"id":"leaf","version":"9"}"#)]);
    let mid = zip_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"mid","version":"2","provides":["mid-alias"],"jars":[{"file":"META-INF/jars/leaf.jar"}]}"#,
        ),
        ("META-INF/jars/leaf.jar", &leaf),
    ]);
    let j = jar(
        d.path(),
        "api.jar",
        &[
            ("fabric.mod.json", br#"{"id":"api","version":"1","jars":[{"file":"META-INF/jars/mid.jar"}]}"#),
            ("META-INF/jars/mid.jar", &mid),
        ],
    );
    let m = jar_meta(&j).unwrap();
    let ids: Vec<&str> = m.nested.iter().map(|(i, _)| i.as_str()).collect();
    assert!(ids.contains(&"mid") && ids.contains(&"mid-alias") && ids.contains(&"leaf"));
}

#[test]
fn jarjar_neoforge_et_repli_sur_l_artifact() {
    let d = tempfile::tempdir().unwrap();
    let inner = zip_bytes(&[("META-INF/mods.toml", b"[[mods]]\nmodId=\"inner_id\"\nversion=\"1.5\"\n")]);
    let meta = br#"{"jars":[
      {"identifier":{"group":"g","artifact":"ignored-name"},"version":{"artifactVersion":"1.5"},"path":"META-INF/jarjar/inner.jar"},
      {"identifier":{"group":"g","artifact":"lib"},"version":{"artifactVersion":"7.0"},"path":"META-INF/jarjar/lib.jar"}]}"#;
    let j = jar(
        d.path(),
        "j.jar",
        &[
            ("META-INF/jarjar/metadata.json", meta),
            ("META-INF/jarjar/inner.jar", &inner),
            ("META-INF/jarjar/lib.jar", b"pas un zip"),
        ],
    );
    let m = jar_meta(&j).unwrap();
    assert!(m.nested.contains(&("inner_id".to_string(), Some("1.5".to_string()))));
    assert!(m.nested.contains(&("lib".to_string(), Some("7.0".to_string()))));
    assert!(m.is_empty());
}

#[test]
fn jar_sans_metadonnees_et_jar_illisible() {
    let d = tempfile::tempdir().unwrap();
    let j = jar(d.path(), "x.jar", &[("a.txt", b"x")]);
    assert!(jar_meta(&j).unwrap().is_empty());
    std::fs::write(d.path().join("bad.jar"), b"nope").unwrap();
    assert!(jar_meta(&d.path().join("bad.jar")).is_none());
}
