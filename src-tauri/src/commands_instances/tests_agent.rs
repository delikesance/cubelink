use super::agent::{
    agent_supported, javaagent_arg, noauth_enabled, plain_windows_path, with_join, with_map, with_test_noauth,
};
use super::launch_events::{agent_crash_marker, is_failure};
use core_lib::launch_run::LaunchEvent;
use core_lib::types::Loader;

#[test]
fn agent_supporte_selon_version_java_et_loader() {
    use Loader::*;
    let ok = |j, jm, v, l, join, t| agent_supported(j, jm, v, l, join, t);
    // moderne : inchangé (Java >= jar), table SRG sans effet
    assert_eq!(ok(Some(21), 8, "1.21.1", Fabric, false, false), Ok(()));
    assert_eq!(ok(Some(21), 17, "26.1", NeoForge, true, false), Ok(()));
    assert_eq!(ok(Some(17), 17, "1.20.1", Forge, false, false), Ok(()));
    assert_eq!(ok(None, 17, "1.21.1", Vanilla, false, false), Ok(()));
    assert_eq!(ok(Some(21), 17, "snapshot-inconnu", Vanilla, false, false), Ok(()));
    // 1.13 → 1.16 sous Java 8 : seulement si le jar est en classfile 52
    assert_eq!(ok(Some(8), 8, "1.16.5", Fabric, false, false), Ok(()));
    assert!(ok(Some(8), 17, "1.16.5", Fabric, false, false).is_err());
    assert!(ok(Some(8), 17, "1.14.4", Forge, true, false).is_err());
    // Java < 8 : jamais
    assert!(ok(Some(7), 8, "1.7.10", Forge, false, true).is_err());
    assert!(ok(Some(6), 8, "1.21.1", Fabric, false, false).is_err());
    // legacy : Forge + hôte + table + Java 8 avec jar 52
    for v in ["1.7.10", "1.8.9", "1.12.2"] {
        assert_eq!(ok(Some(8), 8, v, Forge, false, true), Ok(()), "{v}");
        assert!(ok(Some(8), 8, v, Forge, false, false).is_err(), "{v} sans table");
        assert!(ok(Some(8), 8, v, Forge, true, true).is_err(), "{v} invité");
        assert!(ok(Some(8), 8, v, Vanilla, false, true).is_err(), "{v} vanilla");
        assert!(ok(Some(8), 8, v, Fabric, false, true).is_err(), "{v} fabric");
        assert!(ok(Some(8), 17, v, Forge, false, true).is_err(), "{v} jar Java 17 sous Java 8");
        assert!(ok(None, 8, v, Forge, false, true).is_err(), "{v} Java inconnue");
    }
    // Java 17 sur legacy avec jar 52 : accepté (Java plus récente)
    assert_eq!(ok(Some(17), 8, "1.12.2", Forge, false, true), Ok(()));
}

#[test]
fn marqueurs_d_echec_d_agent() {
    for l in [
        "FATAL ERROR in native method: processing of -javaagent failed, appending to system class path failed",
        r"Unable to add \\?\C:\x\a.jar to system class path",
        r"Error opening zip file or JAR manifest missing : \?\C:\a.jar",
        "agent library failed Agent_OnLoad: instrument",
    ] {
        assert!(agent_crash_marker(l), "{l}");
    }
    assert!(!agent_crash_marker("[Cubelink] LAN: agent charge (java 25)"));
    assert!(!agent_crash_marker("Exception in thread main"));
    assert!(is_failure(&LaunchEvent::Exited { code: 1 }) && !is_failure(&LaunchEvent::Exited { code: 0 }));
}

/// Premier java trouvé : CUBELINK_TEST_JAVA, JAVA_HOME, JDK usuels, PATH.
fn find_java() -> Option<std::path::PathBuf> {
    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    let mut c: Vec<std::path::PathBuf> = vec![];
    c.extend(std::env::var_os("CUBELINK_TEST_JAVA").map(Into::into));
    c.extend(std::env::var_os("JAVA_HOME").map(|h| std::path::PathBuf::from(h).join("bin").join(exe)));
    for root in [r"C:\Program Files\Microsoft", r"C:\Program Files\Java", r"C:\Program Files\Eclipse Adoptium"] {
        if let Ok(rd) = std::fs::read_dir(root) {
            c.extend(rd.flatten().map(|e| e.path().join("bin").join(exe)));
        }
    }
    c.push(std::path::PathBuf::from(exe));
    c.into_iter()
        .find(|p| std::process::Command::new(p).arg("-version").output().map(|o| o.status.success()).unwrap_or(false))
}

fn run_with_agent(java: &std::path::Path, arg: &str, jar: &std::path::Path) -> (Option<i32>, String) {
    let mut cmd = std::process::Command::new(java);
    core_lib::java::no_window(&mut cmd);
    let o = cmd.arg(arg).arg("-cp").arg(jar).arg("app.cubelink.agent.LanAgent").arg("wait").output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// VRAIE JVM, arguments exacts de la production, chemin avec espaces et caractères non ASCII.
#[test]
fn vraie_jvm_charge_l_agent_et_detecte_les_echecs() {
    let Some(java) = find_java() else {
        eprintln!("SKIP vraie_jvm : aucun java trouvé (CUBELINK_TEST_JAVA)");
        return;
    };
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/resources/cubelink-lan-agent.jar");
    assert!(src.is_file(), "jar de l'agent absent : lance core/resources/lan-agent/build.sh");
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("Mon dossier é");
    std::fs::create_dir_all(&sub).unwrap();
    let jar = sub.join("cubelink-lan-agent.jar");
    std::fs::copy(&src, &jar).unwrap();
    let map = sub.join("table é.map");
    std::fs::write(&map, "# cubelink-lanmap official\nC minecraft fgo\n").unwrap();

    // 1. chemin normal, avec table
    let (code, out) = run_with_agent(&java, &javaagent_arg(&jar, Some(&map)), &jar);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("[Cubelink] LAN:"), "{out}");
    assert!(!agent_crash_marker(&out), "{out}");
    // 2. variante verbatim (bug réel) : normalisée par `javaagent_arg`, et le mal d'origine est reproduit sans elle
    #[cfg(windows)]
    {
        let verb = std::path::PathBuf::from(format!(r"\\?\{}", jar.display()));
        let arg = javaagent_arg(&verb, None);
        assert!(!arg.contains(r"\\?\"), "{arg}");
        let (code, out) = run_with_agent(&java, &arg, &jar);
        assert_eq!(code, Some(0), "{out}");
        let (code, out) = run_with_agent(&java, &format!("-javaagent:{}", verb.display()), &jar);
        assert_ne!(code, Some(0), "{out}");
        assert!(agent_crash_marker(&out), "{out}");
    }
    // 2b. dossier CJK : copié sous un chemin ASCII par `javaagent_arg` (la JVM ne sait pas lire le chemin brut)
    let cjk = dir.path().join("日本語 dossier");
    std::fs::create_dir_all(&cjk).unwrap();
    let jar_cjk = cjk.join("cubelink-lan-agent.jar");
    std::fs::copy(&src, &jar_cjk).unwrap();
    let arg = javaagent_arg(&jar_cjk, None);
    assert!(arg.is_ascii(), "{arg}");
    let (code, out) = run_with_agent(&java, &arg, &jar);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("[Cubelink] LAN:"), "{out}");
    let (raw_code, raw_out) = run_with_agent(&java, &format!("-javaagent:{}", jar_cjk.display()), &jar);
    eprintln!("chemin CJK brut (sans copie) : code {raw_code:?} {}", raw_out.lines().last().unwrap_or(""));
    // 3. jar corrompu : la JVM échoue et la sortie est reconnue par le garde-fou
    let bad = sub.join("corrompu.jar");
    std::fs::write(&bad, b"pas un jar").unwrap();
    let (code, out) = run_with_agent(&java, &javaagent_arg(&bad, None), &jar);
    assert_ne!(code, Some(0), "{out}");
    assert!(agent_crash_marker(&out), "{out}");
}

#[test]
fn noauth_jamais_sans_mode_test_et_variable() {
    assert!(!noauth_enabled(false, Some("1")), "hors mode test");
    assert!(!noauth_enabled(true, None), "sans variable");
    assert!(!noauth_enabled(true, Some("0")));
    assert!(noauth_enabled(true, Some("1")));
    let base = "-javaagent:C:/x/a.jar".to_string();
    assert_eq!(with_test_noauth(base.clone(), false), base, "désactivé : ligne inchangée");
    assert_eq!(with_test_noauth(base.clone(), true), format!("{base}=noauth"));
    assert_eq!(with_test_noauth(format!("{base}=map=m.tiny"), true), format!("{base}=noauth,map=m.tiny"));
}

#[test]
fn option_join_de_l_agent_invite() {
    let base = "-javaagent:C:/x/a.jar".to_string();
    assert_eq!(with_join(base.clone(), "127.0.0.1", 60061), format!("{base}=join=127.0.0.1:60061"));
    // caractères hors liste retirés (pas d'injection d'options dans la ligne de lancement)
    assert_eq!(with_join(base.clone(), "1.2.3.4,noauth", 1), format!("{base}=join=1.2.3.4noauth:1"));
    let j = with_join(base.clone(), "127.0.0.1", 5);
    assert_eq!(with_map(j, std::path::Path::new("m.tiny")), format!("{base}=join=127.0.0.1:5,map=m.tiny"));
    assert_eq!(with_map(base.clone(), std::path::Path::new("m.tiny")), format!("{base}=map=m.tiny"));
    assert!(!with_join(base, "127.0.0.1", 5).contains("noauth"), "invité : jamais noauth");
}

#[test]
fn chemin_agent_sans_prefixe_windows_etendu() {
    use std::path::Path;
    // Bug réel : « Unable to add \\?\C:\...\cubelink-lan-agent.jar to system class path » (la JVM plante).
    assert_eq!(
        plain_windows_path(Path::new(r"\\?\C:\Users\x\AppData\Local\Cubelink\a.jar")),
        Path::new(r"C:\Users\x\AppData\Local\Cubelink\a.jar")
    );
    assert_eq!(plain_windows_path(Path::new(r"\\?\UNC\srv\share\a.jar")), Path::new(r"\\srv\share\a.jar"));
    assert_eq!(plain_windows_path(Path::new(r"C:\a\b.jar")), Path::new(r"C:\a\b.jar"));
    assert_eq!(plain_windows_path(Path::new("/tmp/a.jar")), Path::new("/tmp/a.jar"));
}
