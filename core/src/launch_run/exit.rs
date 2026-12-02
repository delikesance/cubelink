//! Causes de fin du jeu : signaux, code de sortie et rapport de plantage.

use super::*;

/// Signal ayant terminé le processus (Unix seulement ; `None` sous Windows ou pour une sortie normale).
#[cfg(unix)]
pub(super) fn exit_signal(st: &ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(st)
}

#[cfg(not(unix))]
pub(super) fn exit_signal(_st: &ExitStatus) -> Option<i32> {
    None
}

pub(super) fn signal_name(n: i32) -> Option<&'static str> {
    Some(match n {
        4 => "SIGILL",
        6 => "SIGABRT",
        7 => "SIGBUS",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        15 => "SIGTERM",
        _ => return None,
    })
}

/// La cause entre parenthèses : « code N » ou « signal N, NOM » (sans code de sortie, le processus a été tué).
pub(super) fn cause(code: i32, signal: Option<i32>) -> String {
    match signal {
        Some(n) => match signal_name(n) {
            Some(name) => format!("signal {n}, {name}"),
            None => format!("signal {n}"),
        },
        None => format!("code {code}"),
    }
}

/// Explication à ajouter pour un signal connu.
pub(super) fn signal_hint(signal: Option<i32>) -> Option<&'static str> {
    match signal? {
        9 => Some("Le système a probablement arrêté le jeu faute de mémoire : réduis la mémoire allouée à l'instance."),
        4 | 6 | 7 | 11 => Some("Plantage natif de la JVM ou du pilote graphique."),
        _ => None,
    }
}

/// Rapport de plantage le plus récent depuis `since` : `crash-reports/` (Minecraft) ou `hs_err_pid*.log` dans `cwd` (JVM).
/// Pour la JVM, `hs_err_pid<pid>.log` est préféré ; à défaut (commande d'enrobage, le PID suivi n'est pas celui de la JVM),
/// n'importe quel `hs_err_pid*.log` récent convient.
pub(super) async fn recent_crash_report(cwd: &Path, since: SystemTime, pid: u32) -> Option<PathBuf> {
    let since = since.checked_sub(Duration::from_secs(2)).unwrap_or(since);
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut keep = |modified: SystemTime, path: PathBuf| {
        if modified >= since && best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, path));
        }
    };
    if let Ok(mut rd) = tokio::fs::read_dir(cwd.join("crash-reports")).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            if let Ok(m) = e.metadata().await.and_then(|m| m.modified()) {
                keep(m, e.path());
            }
        }
    }
    let exact = format!("hs_err_pid{pid}.log");
    let mut hs_exact: Option<(SystemTime, PathBuf)> = None;
    let mut hs_any: Option<(SystemTime, PathBuf)> = None;
    if let Ok(mut rd) = tokio::fs::read_dir(cwd).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("hs_err_pid") && name.ends_with(".log")) {
                continue;
            }
            let Ok(m) = e.metadata().await.and_then(|m| m.modified()) else { continue };
            if m < since {
                continue;
            }
            let slot = if name == exact { &mut hs_exact } else { &mut hs_any };
            if slot.as_ref().is_none_or(|(t, _)| m > *t) {
                *slot = Some((m, e.path()));
            }
        }
    }
    // Le rapport de la JVM supervisée l'emporte sur un fichier plus récent mais d'un autre processus.
    if let Some((m, p)) = hs_exact.or(hs_any) {
        keep(m, p);
    }
    best.map(|(_, p)| p)
}

pub(super) async fn crash_message(
    code: i32,
    signal: Option<i32>,
    early: bool,
    cwd: &Path,
    since: SystemTime,
    pid: u32,
    last: Option<String>,
) -> String {
    let cause = cause(code, signal);
    let mut msg = if let Some(report) = recent_crash_report(cwd, since, pid).await {
        format!("Le jeu a planté ({cause}). Rapport de plantage : {}", report.display())
    } else if signal.is_some() {
        format!("Le jeu a été interrompu ({cause}).")
    } else if early {
        format!("Le jeu s'est arrêté dès le démarrage ({cause}). Vérifiez la version de Java et les arguments JVM.")
    } else {
        format!("Le jeu s'est fermé de façon inattendue ({cause}).")
    };
    if let Some(hint) = signal_hint(signal) {
        msg.push(' ');
        msg.push_str(hint);
    }
    if let Some(l) = last.filter(|l| !l.trim().is_empty()) {
        msg.push_str(&format!(" Dernier message : {l}"));
    }
    msg
}
