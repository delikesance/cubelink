//! Tests des arguments JVM par défaut.

use super::args::{default_jvm_args, idle_heap_release_args, split_jvm_args};

#[test]
fn windows_untouched_and_linux_heap_not_reserved() {
    assert!(default_jvm_args(true, Some(21), &[]).is_empty());
    let l = default_jvm_args(false, Some(21), &[]);
    assert!(!l.iter().any(|a| a.starts_with("-Xms") || a.starts_with("-Xmx")), "{l:?}");
    assert!(l.contains(&"-XX:+UseG1GC".to_string()));
    assert!(l.contains(&"-XX:G1PeriodicGCInterval=60000".to_string()));
}

#[test]
fn idle_release_only_from_java_12() {
    assert!(idle_heap_release_args(None).is_empty());
    assert!(idle_heap_release_args(Some(8)).is_empty());
    assert!(idle_heap_release_args(Some(11)).is_empty());
    assert_eq!(idle_heap_release_args(Some(12)), vec!["-XX:G1PeriodicGCInterval=60000"]);
    // Java 8 (Minecraft 1.12) : l'option l'empêcherait de démarrer.
    assert!(!default_jvm_args(false, Some(8), &[]).iter().any(|a| a.contains("Periodic")));
}

#[test]
fn user_heap_and_gc_win() {
    // `-Xms4096M ... -Xmx2G` ferait refuser le démarrage à la JVM ; idem pour deux ramasse-miettes.
    let l = default_jvm_args(false, Some(21), &split_jvm_args("-Xmx2G -XX:+UseZGC"));
    assert!(!l.iter().any(|a| a.starts_with("-Xms")));
    assert!(!l.iter().any(|a| a.contains("G1") || a.contains("MaxGCPause")));
    let l = default_jvm_args(false, Some(21), &split_jvm_args("-XX:+UseG1GC"));
    assert!(!l.contains(&"-XX:+UseG1GC".to_string()));
}
