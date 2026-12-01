use super::*;
use serde_json::json;

fn names(libs: &[Library]) -> Vec<&str> {
    libs.iter().map(|l| l.name.as_str()).collect()
}

fn osx_rules_lib() -> Value {
    json!({
        "name": "ca.weblite:java-objc-bridge:1.1",
        "downloads": {"artifact": {
            "path": "ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar",
            "sha1": "1227f9e0666314f9de41477e3ec277e542ed7f7b", "size": 91947,
            "url": "https://libraries.minecraft.net/ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar"}},
        "rules": [{"action": "allow", "os": {"name": "osx"}}]
    })
}

#[test]
fn rules_osx_only_and_deny() {
    let allow_osx = osx_rules_lib();
    let deny_osx = json!({
        "name": "org.example:a:1",
        "rules": [{"action": "allow"}, {"action": "deny", "os": {"name": "osx"}}]
    });
    let allow_linux = json!({
        "name": "org.example:b:1",
        "rules": [{"action": "allow", "os": {"name": "linux"}}]
    });
    let libs = [allow_osx, deny_osx, allow_linux];
    let w = resolve(&libs, Os::Windows, Arch::X86_64).unwrap();
    assert_eq!(names(&w), ["org.example:a:1"]);
    let l = resolve(&libs, Os::Linux, Arch::X86_64).unwrap();
    assert_eq!(names(&l), ["org.example:a:1", "org.example:b:1"]);
    let m = resolve(&libs, Os::Osx, Arch::Arm64).unwrap();
    assert_eq!(names(&m), ["ca.weblite:java-objc-bridge:1.1"]);
}

#[test]
fn rules_disallow_ancien_est_un_deny() {
    // Les JSON de version anciens (1.14.x a 1.16.x) ecrivent "disallow" au lieu de "deny".
    let lib = json!({
        "name": "org.example:d:1",
        "rules": [{"action": "allow"}, {"action": "disallow", "os": {"name": "osx"}}]
    });
    let w = resolve(std::slice::from_ref(&lib), Os::Windows, Arch::X86_64).unwrap();
    assert_eq!(names(&w), ["org.example:d:1"]);
    let m = resolve(&[lib], Os::Osx, Arch::Arm64).unwrap();
    assert!(names(&m).is_empty());
}

#[test]
fn rules_arch_features_and_version() {
    let arm = json!({"name": "a:b:1", "rules": [{"action": "allow", "os": {"name": "osx", "arch": "arm64"}}]});
    let x86 = json!({"name": "a:c:1", "rules": [{"action": "allow", "os": {"arch": "x86"}}]});
    let feat = json!({"name": "a:d:1", "rules": [{"action": "allow", "features": {"is_demo_user": true}}]});
    let ver = json!({"name": "a:e:1", "rules": [{"action": "allow", "os": {"name": "windows", "version": "^10\\."}}]});
    let libs = [arm, x86, feat, ver];
    assert_eq!(names(&resolve(&libs, Os::Osx, Arch::Arm64).unwrap()), ["a:b:1"]);
    assert_eq!(names(&resolve(&libs, Os::Windows, Arch::X86).unwrap()), ["a:c:1", "a:e:1"]);
    assert_eq!(names(&resolve(&libs, Os::Windows, Arch::X86_64).unwrap()), ["a:e:1"]);
}

#[test]
fn natives_legacy_classifiers() {
    let lib = json!({
        "name": "org.lwjgl.lwjgl:lwjgl-platform:2.9.4-nightly-20150209",
        "natives": {"linux": "natives-linux", "osx": "natives-osx", "windows": "natives-windows"},
        "extract": {"exclude": ["META-INF/"]},
        "downloads": {"classifiers": {
            "natives-windows": {
                "path": "org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-windows.jar",
                "sha1": "b84d5102b9dbfabfeb5e43c7e2828d98a7fc80e0", "size": 578680,
                "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-windows.jar"}
        }}
    });
    let r = resolve(std::slice::from_ref(&lib), Os::Windows, Arch::X86_64).unwrap();
    assert_eq!(r.len(), 1);
    assert!(r[0].is_native);
    assert!(r[0].path.ends_with("natives-windows.jar"));
    assert_eq!(r[0].extract_excludes, ["META-INF/"]);
    assert_eq!(r[0].size, Some(578680));
}

#[test]
fn natives_arch_placeholder_and_missing_os() {
    let lib = json!({
        "name": "tv.twitch:twitch-platform:5.16",
        "natives": {"windows": "natives-windows-${arch}"}
    });
    let w64 = resolve(std::slice::from_ref(&lib), Os::Windows, Arch::X86_64).unwrap();
    assert!(w64[0].path.ends_with("twitch-platform-5.16-natives-windows-64.jar"));
    let w32 = resolve(std::slice::from_ref(&lib), Os::Windows, Arch::X86).unwrap();
    assert!(w32[0].path.ends_with("natives-windows-32.jar"));
    assert!(w32[0].url.starts_with(MOJANG_LIBS_URL));
    assert!(resolve(&[lib], Os::Linux, Arch::X86_64).unwrap().is_empty());
}

#[test]
fn modern_lwjgl_natives_are_normal_libraries() {
    let lib = json!({
        "name": "org.lwjgl:lwjgl:3.3.3:natives-windows",
        "downloads": {"artifact": {
            "path": "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar",
            "sha1": "9ec4ce0c2ef1e9e6ab1b2ac1d4b4ad3e1dbd62ab", "size": 141122,
            "url": "https://libraries.minecraft.net/org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"}},
        "rules": [{"action": "allow", "os": {"name": "windows"}}]
    });
    let r = resolve(std::slice::from_ref(&lib), Os::Windows, Arch::X86_64).unwrap();
    assert!(!r[0].is_native);
    assert_eq!(r[0].sha1.as_deref(), Some("9ec4ce0c2ef1e9e6ab1b2ac1d4b4ad3e1dbd62ab"));
    assert!(resolve(&[lib], Os::Linux, Arch::X86_64).unwrap().is_empty());
}

#[test]
fn legacy_name_only() {
    let lib = json!({"name": "net.fabricmc:fabric-loader:0.16.0", "url": "https://maven.fabricmc.net/"});
    let plain = json!({"name": "com.google.guava:guava:31.1-jre"});
    let r = resolve(&[lib, plain], Os::Linux, Arch::X86_64).unwrap();
    assert_eq!(r[0].path, "net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar");
    assert_eq!(r[0].url, "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.16.0/fabric-loader-0.16.0.jar");
    assert_eq!(r[1].url, "https://libraries.minecraft.net/com/google/guava/guava/31.1-jre/guava-31.1-jre.jar");
    assert_eq!(r[1].sha1, None);
}

#[test]
fn maven_path_classifier() {
    assert_eq!(
        maven_path("org.lwjgl:lwjgl:3.3.3:natives-windows").unwrap(),
        "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"
    );
    assert_eq!(maven_path("a.b:c:1@zip").unwrap(), "a/b/c/1/c-1.zip");
    assert!(maven_path("a:b").is_err());
}

#[test]
fn classpath_excludes_natives() {
    let natives = json!({"name": "x:nat:1", "natives": {"windows": "natives-windows"}});
    let normal = json!({"name": "x:lib:1"});
    let r = resolve(&[natives, normal], Os::Windows, Arch::X86_64).unwrap();
    assert_eq!(r.len(), 2);
    let cp = classpath(&r, Path::new("libs"));
    assert_eq!(cp, vec![Path::new("libs").join("x/lib/1/lib-1.jar")]);
}

#[test]
fn malformed_is_invalid() {
    for bad in [
        json!("texte"),
        json!({"rules": []}),
        json!({"name": "pas-maven"}),
        json!({"name": "a:b:1", "rules": "oops"}),
        json!({"name": "a:b:1", "rules": [{"os": {"name": "osx"}}]}),
        json!({"name": "a:b:1", "natives": 3}),
    ] {
        assert!(matches!(resolve(&[bad], Os::Linux, Arch::X86_64), Err(Error::Invalid(_))));
    }
}
