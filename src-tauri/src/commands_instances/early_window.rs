//! Réglage `earlyWindowControl` du `fml.toml` d'une instance (NeoForge / Forge).

/// Met `earlyWindowControl = <on>` dans le `fml.toml` de l'instance (cree le fichier au besoin). Sans effet s'il l'est deja.
pub(super) fn set_early_window(path: &std::path::Path, on: bool) -> std::io::Result<()> {
    let cur = std::fs::read_to_string(path).unwrap_or_default();
    let out = early_window(&cur, on);
    if out != cur {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, out)?;
    }
    Ok(())
}

/// Pur : texte du `fml.toml` avec `earlyWindowControl = <on>` (ligne remplacee, ou ajoutee en tete du fichier).
pub(super) fn early_window(toml: &str, on: bool) -> String {
    let line = format!("earlyWindowControl = {on}");
    let is_key =
        |l: &str| l.trim_start().strip_prefix("earlyWindowControl").is_some_and(|r| r.trim_start().starts_with('='));
    if toml.lines().any(is_key) {
        let mut out: Vec<String> = toml.lines().map(|l| if is_key(l) { line.clone() } else { l.to_string() }).collect();
        if toml.ends_with('\n') {
            out.push(String::new());
        }
        return out.join("\n");
    }
    format!("{line}\n{toml}")
}

#[cfg(test)]
mod early_window_tests {
    use super::early_window;

    #[test]
    fn ajoute_remplace_et_est_idempotent() {
        assert_eq!(early_window("", false), "earlyWindowControl = false\n");
        assert_eq!(early_window("a = 1\n", false), "earlyWindowControl = false\na = 1\n");
        let r = early_window("x = 2\n#c\nearlyWindowControl = true\ny = 3\n", false);
        assert_eq!(r, "x = 2\n#c\nearlyWindowControl = false\ny = 3\n");
        assert_eq!(early_window(&r, false), r);
        assert_eq!(early_window(&r, true), "x = 2\n#c\nearlyWindowControl = true\ny = 3\n");
    }
}
