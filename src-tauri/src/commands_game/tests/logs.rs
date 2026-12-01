//! Journal du jeu.

use super::*;

#[test]
fn logs_fin_de_fichier_coupee_sur_une_ligne() {
    let dir = tempfile::tempdir().unwrap();
    let (st, _) = test_state(dir.path());
    assert_eq!(st.instances_logs("abc").unwrap(), "");
    let ld = st.paths.logs.join("abc");
    std::fs::create_dir_all(&ld).unwrap();
    std::fs::write(ld.join("latest.log"), "un\ndeux\ntrois\n").unwrap();
    assert_eq!(st.instances_logs("abc").unwrap(), "un\ndeux\ntrois\n");
    let big: String = (0..80_000).map(|n| format!("ligne {n}\n")).collect();
    assert!(big.len() as u64 > MAX_LOG_BYTES);
    std::fs::write(ld.join("latest.log"), &big).unwrap();
    let t = st.instances_logs("abc").unwrap();
    assert!(t.len() as u64 <= MAX_LOG_BYTES);
    assert!(t.starts_with("ligne ") && t.ends_with("ligne 79999\n"));
    let first: u64 = t.lines().next().unwrap()[6..].parse().unwrap();
    assert!(big.contains(&format!("ligne {}\n", first - 1)), "début coupé proprement");
}

#[test]
fn lots_de_logs() {
    let mut b = LogBatcher::default();
    assert!(b.take().is_none());
    b.push("a");
    b.push("b");
    assert_eq!(b.take().as_deref(), Some("a\nb"));
    for n in 0..(MAX_BATCH_LINES + 10) {
        b.push(&n.to_string());
    }
    let t = b.take().unwrap();
    assert_eq!(t.lines().count(), MAX_BATCH_LINES);
    assert!(t.starts_with("10\n"));
}
