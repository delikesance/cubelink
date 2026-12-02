//! Tests du découpage des arguments JVM et de leur validation.

use super::args::{split_args_shell, split_jvm_args};
use super::tests::{spec, store};
use super::validate::{validate_jvm_args, validate_wrapper};

fn sp(s: &str, esc: bool) -> Vec<String> {
    split_args_shell(s, esc).unwrap()
}

#[test]
fn split_args_basics() {
    assert!(sp("", true).is_empty());
    assert!(sp("   ", true).is_empty());
    assert_eq!(sp("-Xmx2G  -XX:+UseG1GC", true), vec!["-Xmx2G", "-XX:+UseG1GC"]);
    assert_eq!(sp("-Dk=\"a b\"", true), vec!["-Dk=a b"]);
    assert_eq!(sp("'a b' c", true), vec!["a b", "c"]);
    assert_eq!(sp("\"\"", true), vec![""]);
    assert_eq!(sp("-Dk=''", true), vec!["-Dk="]);
    assert_eq!(sp("a\"b c\"d", true), vec!["ab cd"]);
    assert_eq!(sp("'say \"hi\"'", true), vec!["say \"hi\""]);
}

#[test]
fn split_args_windows_path_with_spaces() {
    let v = sp("-javaagent:\"C:\\Users\\Jean Dupont\\agent.jar\" -Xss1M", false);
    assert_eq!(v, vec!["-javaagent:C:\\Users\\Jean Dupont\\agent.jar", "-Xss1M"]);
}

#[test]
fn split_args_backslashes() {
    assert_eq!(sp("a\\ b", true), vec!["a b"]);
    assert_eq!(sp("a\\ b", false), vec!["a\\", "b"]);
    assert_eq!(sp("\"a\\\"b\"", true), vec!["a\"b"]);
    assert_eq!(sp("\"a\\nb\"", true), vec!["a\\nb"]);
    assert!(split_args_shell("a\\", true).is_err());
}

#[test]
fn split_args_unclosed_is_error_and_split_jvm_args_falls_back() {
    assert!(split_args_shell("-Dx=\"abc", true).is_err());
    assert!(split_args_shell("'abc", false).is_err());
    assert_eq!(split_jvm_args("-Dx=\"abc def"), vec!["-Dx=\"abc", "def"]);
}

#[test]
fn split_wrapper_with_quoted_path() {
    assert_eq!(sp("gamemoderun \"/opt/my tools/x\"", true), vec!["gamemoderun", "/opt/my tools/x"]);
}

#[test]
fn validate_rejects_unclosed_quote() {
    assert!(validate_jvm_args("-Dk=\"a b").is_err());
    assert!(validate_wrapper("gamemoderun \"x").is_err());
    assert_eq!(validate_jvm_args(" -javaagent:\"/tmp/a b/x.jar\" ").unwrap(), "-javaagent:\"/tmp/a b/x.jar\"");
    assert!(validate_wrapper("gamemoderun 'my tool'").is_ok());
    let (_t, s) = store();
    let i = s.create("A", "1.21.1", spec(), 2048).unwrap();
    let e = s.update(&i.id, None, None, None, Some("-Dk=\"a"), None).unwrap_err();
    assert!(e.to_string().contains("guillemet non fermé"), "{e}");
}

#[test]
fn ancienne_valeur_mal_fermee_renvoyee_telle_quelle_ne_bloque_pas_l_enregistrement() {
    let (_t, s) = store();
    let i = s.create("A", "1.21.1", spec(), 2048).unwrap();
    let mut stored = s.read_meta(&i.id).unwrap();
    stored.instance.jvm_args = "-Dname=O'Brien".into();
    stored.instance.wrapper = "gamemoderun \"x".into();
    s.write_meta(&i.id, &stored).unwrap();
    // Même valeur renvoyée avec un autre champ : accepté, la valeur est conservée.
    let u = s.update(&i.id, Some("B"), None, None, Some("-Dname=O'Brien"), Some("gamemoderun \"x")).unwrap();
    assert_eq!((u.name.as_str(), u.jvm_args.as_str(), u.wrapper.as_str()), ("B", "-Dname=O'Brien", "gamemoderun \"x"));
    // Une autre valeur mal fermée reste refusée.
    assert!(s.update(&i.id, None, None, None, Some("-Dk=\"a"), None).is_err());
}

#[cfg(unix)]
#[test]
fn real_process_receives_quoted_args_as_single_argument() {
    // Faux `java` : écrit un argument par ligne, puis on vérifie ce que le processus a réellement reçu.
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("args.txt");
    let args = split_jvm_args("-javaagent:\"/tmp/a b/agent.jar\" -Dk='x y'");
    let st = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'", out.display()))
        .arg("fake-java")
        .args(&args)
        .status()
        .unwrap();
    assert!(st.success());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "-javaagent:/tmp/a b/agent.jar\n-Dk=x y\n");
}
