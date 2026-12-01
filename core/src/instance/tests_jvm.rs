//! Tests des arguments JVM par défaut.

use super::args::{split_jvm_args, default_jvm_args};

#[test]
fn windows_untouched_and_linux_fixed_heap() {
    assert!(default_jvm_args(true, 4096, &[]).is_empty());
    let l = default_jvm_args(false, 4096, &[]);
    assert_eq!(l[0], "-Xms4096M");
    assert!(l.contains(&"-XX:+UseG1GC".to_string()));
}

#[test]
fn user_heap_and_gc_win() {
    // `-Xms4096M ... -Xmx2G` ferait refuser le démarrage à la JVM ; idem pour deux ramasse-miettes.
    let l = default_jvm_args(false, 4096, &split_jvm_args("-Xmx2G -XX:+UseZGC"));
    assert!(!l.iter().any(|a| a.starts_with("-Xms")));
    assert!(!l.iter().any(|a| a.contains("G1") || a.contains("MaxGCPause")));
    let l = default_jvm_args(false, 4096, &split_jvm_args("-XX:+UseG1GC"));
    assert!(l.contains(&"-Xms4096M".to_string()));
    assert!(!l.contains(&"-XX:+UseG1GC".to_string()));
}
