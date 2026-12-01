//! Commande réellement lancée : wrapper, plan de lancement.

use super::*;

/// Place la commande d'enrobage devant Java : `wrapper[0]` devient le programme, Java son argument. Rend le programme, les
/// arguments, les arguments affichés (secrets masqués) et si l'enrobage s'applique. Sans effet sous Windows.
pub(super) fn wrap(
    wrapper: &[String],
    java: &Path,
    args: &[String],
    shown: Vec<String>,
) -> (PathBuf, Vec<String>, Vec<String>, bool) {
    // Forme courante `VAR=valeur commande` (ex. `__NV_PRIME_RENDER_OFFLOAD=1 mangohud`) : passe par `env`, comme un shell.
    let with_env: Vec<String>;
    let wrapper = if wrapper.first().is_some_and(|w| is_env_assignment(w)) {
        with_env = std::iter::once("env".to_string()).chain(wrapper.iter().cloned()).collect();
        &with_env[..]
    } else {
        wrapper
    };
    match wrapper.split_first() {
        Some((first, rest)) if !cfg!(windows) => {
            let head: Vec<String> =
                rest.iter().cloned().chain(std::iter::once(java.to_string_lossy().into_owned())).collect();
            let all = head.iter().cloned().chain(args.iter().cloned()).collect();
            let shown = head.into_iter().chain(shown).collect();
            (PathBuf::from(first), all, shown, true)
        }
        _ => (java.to_path_buf(), args.to_vec(), shown, false),
    }
}

/// `NOM=valeur` avec un nom de variable valide (lettres, chiffres, `_`, pas de chiffre en tête).
pub(super) fn is_env_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(k, _)| {
        !k.is_empty()
            && !k.starts_with(|c: char| c.is_ascii_digit())
            && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

pub(super) struct Plan {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) shown_args: Vec<String>,
    /// `program` est la commande d'enrobage, et non Java.
    pub(super) wrapped: bool,
    pub(super) cwd: PathBuf,
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) hide_first_window: bool,
    /// Linux : voir `RunOptions::force_x11`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) force_x11: bool,
    pub(super) secrets: Vec<String>,
    pub(super) log_dir: PathBuf,
    pub(super) opts: RunOptions,
}
