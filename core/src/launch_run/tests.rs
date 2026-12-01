//! Tests du lancement.

#[test]
fn la_ligne_de_commande_du_journal_se_relit_a_l_identique() {
    let args = vec![
        "-DFabricMcEmu= net.minecraft.client.main.Main ".to_string(),
        "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
    ];
    let line = super::header_line(std::path::Path::new("/usr/bin/java"), &args);
    let back = crate::instance::split_args_shell(line.strip_prefix("# ").unwrap(), false).unwrap();
    assert_eq!(back, ["/usr/bin/java".to_string(), args[0].clone(), args[1].clone()]);
}

use super::exit::{crash_message, recent_crash_report};
use super::plan::Plan;
use super::process::start;
use super::*;
use futures_util::StreamExt;

fn script(lines: &[&str]) -> (PathBuf, Vec<String>) {
    if cfg!(windows) {
        (PathBuf::from("cmd"), vec!["/C".into(), lines.join(" & ")])
    } else {
        (PathBuf::from("sh"), vec!["-c".into(), lines.join("; ")])
    }
}

fn plan(lines: &[&str], dir: &Path, secrets: &[&str], opts: RunOptions) -> Plan {
    let (program, args) = script(lines);
    let cwd = dir.join("game");
    std::fs::create_dir_all(&cwd).unwrap();
    Plan {
        program,
        shown_args: args.iter().map(|a| secrets.iter().fold(a.clone(), |a, s| a.replace(s, MASK))).collect(),
        args,
        cwd,
        wrapped: false,
        hide_first_window: false,
        force_x11: false,
        secrets: secrets.iter().map(|s| s.to_string()).collect(),
        log_dir: dir.join("logs"),
        opts,
    }
}

fn fast() -> RunOptions {
    RunOptions { kill_grace: Duration::from_millis(300), ..RunOptions::default() }
}

async fn collect(game: &mut RunningGame) -> Vec<LaunchEvent> {
    let mut rx = game.events().unwrap();
    let mut all = vec![];
    while let Some(e) = rx.recv().await {
        let end = matches!(e, LaunchEvent::Exited { .. } | LaunchEvent::Failed { .. });
        all.push(e);
        if end {
            break;
        }
    }
    all
}

#[tokio::test]
async fn exit_zero_writes_witness_in_cwd() {
    let d = tempfile::tempdir().unwrap();
    let mut g = start(plan(&["echo ok> witness.txt", "echo hello", "exit 0"], d.path(), &[], fast())).await.unwrap();
    let evs = collect(&mut g).await;
    assert!(matches!(evs.first(), Some(LaunchEvent::Started { .. })));
    assert!(evs.iter().any(|e| matches!(e, LaunchEvent::Output(l) if l.trim() == "hello")));
    assert_eq!(evs.last(), Some(&LaunchEvent::Exited { code: 0 }));
    assert!(d.path().join("game/witness.txt").exists());
    let log = std::fs::read_to_string(d.path().join("logs/latest.log")).unwrap();
    assert!(log.contains("hello"));
}

#[tokio::test]
async fn exit_one_reports_failure_with_message() {
    let d = tempfile::tempdir().unwrap();
    let mut g = start(plan(&["echo boom 1>&2", "exit 1"], d.path(), &[], fast())).await.unwrap();
    let evs = collect(&mut g).await;
    match evs.last() {
        Some(LaunchEvent::Failed { message }) => {
            assert!(message.contains("code 1"), "{message}");
            assert!(message.contains("boom"), "{message}");
        }
        other => panic!("attendu Failed, obtenu {other:?}"),
    }
}

#[tokio::test]
async fn crash_report_is_mentioned() {
    let d = tempfile::tempdir().unwrap();
    let p = plan(&["exit 1"], d.path(), &[], fast());
    std::fs::create_dir_all(p.cwd.join("crash-reports")).unwrap();
    std::fs::write(p.cwd.join("crash-reports/crash-test.txt"), "x").unwrap();
    let mut g = start(p).await.unwrap();
    match collect(&mut g).await.last() {
        Some(LaunchEvent::Failed { message }) => {
            assert!(message.contains("a planté") && message.contains("crash-test.txt"), "{message}")
        }
        other => panic!("{other:?}"),
    }
}

#[cfg(unix)]
async fn failed_message(lines: &[&str], setup: impl FnOnce(&Path)) -> (String, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    let p = plan(lines, d.path(), &[], fast());
    setup(&p.cwd);
    let mut g = start(p).await.unwrap();
    match collect(&mut g).await.last() {
        Some(LaunchEvent::Failed { message }) => (message.clone(), d),
        other => panic!("attendu Failed, obtenu {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sigkill_is_explained_as_memory() {
    let (m, _d) = failed_message(&["kill -9 $$"], |_| {}).await;
    assert!(m.contains("signal 9, SIGKILL") && m.contains("mémoire"), "{m}");
    assert!(!m.contains("code -1"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn sigsegv_is_a_native_crash() {
    let (m, _d) = failed_message(&["kill -SEGV $$"], |_| {}).await;
    assert!(m.contains("SIGSEGV") && m.contains("Plantage natif"), "{m}");
    assert!(!m.contains("code -1"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn other_signal_is_named_by_number() {
    let (m, _d) = failed_message(&["kill -USR1 $$"], |_| {}).await;
    assert!(m.contains("signal 10") && !m.contains("code -1"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn hs_err_of_another_pid_is_mentioned_with_signal() {
    let (m, _d) =
        failed_message(&["kill -SEGV $$"], |cwd| std::fs::write(cwd.join("hs_err_pid424242.log"), "x").unwrap()).await;
    assert!(m.contains("a planté") && m.contains("hs_err_pid424242.log") && m.contains("SIGSEGV"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn hs_err_is_mentioned_for_exit_code_too() {
    let (m, _d) = failed_message(&["exit 134"], |cwd| std::fs::write(cwd.join("hs_err_pid1.log"), "x").unwrap()).await;
    assert!(m.contains("code 134") && m.contains("hs_err_pid1.log"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn old_hs_err_is_ignored() {
    let (m, _d) = failed_message(&["kill -9 $$"], |cwd| {
        let f = std::fs::File::create(cwd.join("hs_err_pid7.log")).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
    })
    .await;
    assert!(!m.contains("hs_err_pid"), "{m}");
}

#[tokio::test]
async fn recent_crash_report_prefers_the_supervised_pid() {
    let d = tempfile::tempdir().unwrap();
    let since = SystemTime::now() - Duration::from_secs(10);
    std::fs::write(d.path().join("hs_err_pid5.log"), "x").unwrap();
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(d.path().join("hs_err_pid9.log"), "x").unwrap();
    let r = recent_crash_report(d.path(), since, 5).await.unwrap();
    assert!(r.ends_with("hs_err_pid5.log"), "{r:?}");
    let r = recent_crash_report(d.path(), since, 77).await.unwrap();
    assert!(r.ends_with("hs_err_pid9.log"), "{r:?}");
    assert!(recent_crash_report(&d.path().join("absent"), since, 5).await.is_none());
}

#[tokio::test]
async fn crash_message_without_signal_keeps_code() {
    let d = tempfile::tempdir().unwrap();
    let m = crash_message(3, None, false, d.path(), SystemTime::now(), 1, None).await;
    assert!(m.contains("(code 3)") && !m.contains("signal"), "{m}");
    let m = crash_message(-1, Some(6), true, d.path(), SystemTime::now(), 1, None).await;
    assert!(m.contains("signal 6, SIGABRT") && m.contains("Plantage natif") && !m.contains("dès le démarrage"), "{m}");
    let m = crash_message(-1, Some(99), false, d.path(), SystemTime::now(), 1, None).await;
    assert!(m.contains("signal 99)"), "{m}");
}

#[cfg(unix)]
#[tokio::test]
async fn requested_kill_stays_exited() {
    let d = tempfile::tempdir().unwrap();
    let mut g = start(plan(&["sleep 30"], d.path(), &[], fast())).await.unwrap();
    let mut rx = g.events().unwrap();
    g.kill().await.unwrap();
    let mut last = None;
    while let Some(e) = rx.recv().await {
        last = Some(e);
    }
    assert!(matches!(last, Some(LaunchEvent::Exited { .. })), "{last:?}");
}

#[tokio::test]
async fn missing_program_is_not_found() {
    let d = tempfile::tempdir().unwrap();
    let mut p = plan(&["exit 0"], d.path(), &[], fast());
    p.program = d.path().join("pas-de-java-ici");
    match start(p).await {
        Err(Error::NotFound(m)) => assert!(m.contains("Java introuvable"), "{m}"),
        Ok(_) => panic!("devrait échouer"),
        Err(e) => panic!("{e}"),
    }
}

/// Chemin « première fenêtre cachée » (Windows) : même suivi que le chemin normal, de bout en bout.
#[cfg(windows)]
#[tokio::test]
async fn hidden_start_same_supervision() {
    let d = tempfile::tempdir().unwrap();
    let hidden = |lines: &[&str]| Plan { hide_first_window: true, ..plan(lines, d.path(), &["s3cret"], fast()) };
    let mut g = start(hidden(&["echo bonjour s3cret", "echo erreur 1>&2", "exit 3"])).await.unwrap();
    assert_ne!(g.pid, 0);
    let evs = collect(&mut g).await;
    assert!(matches!(evs.first(), Some(LaunchEvent::Started { .. })));
    assert!(
        evs.iter().any(|e| matches!(e, LaunchEvent::Output(l) if l.trim() == "bonjour ***")),
        "stdout, secret masqué : {evs:?}"
    );
    assert!(evs.iter().any(|e| matches!(e, LaunchEvent::Output(l) if l.trim() == "erreur")), "stderr : {evs:?}");
    assert!(matches!(evs.last(), Some(LaunchEvent::Failed { .. })), "code de sortie non nul : {evs:?}");
    let log = std::fs::read_to_string(d.path().join("logs/latest.log")).unwrap();
    assert!(log.contains("bonjour ***") && !log.contains("s3cret"), "{log}");
    // sortie normale, arrêt immédiat, abandon
    let mut g = start(hidden(&["exit 0"])).await.unwrap();
    assert_eq!(collect(&mut g).await.last(), Some(&LaunchEvent::Exited { code: 0 }));
    let mut g = start(hidden(&["ping -n 30 127.0.0.1 >nul"])).await.unwrap();
    let mut rx = g.events().unwrap();
    let t = Instant::now();
    g.kill_now().await;
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    let mut last = None;
    while let Some(e) = rx.recv().await {
        last = Some(e);
    }
    assert!(matches!(last, Some(LaunchEvent::Exited { .. })), "{last:?}");
    let missing = Plan { program: PathBuf::from(r"C:\introuvable\java.exe"), ..hidden(&["exit 0"]) };
    assert!(matches!(start(missing).await, Err(Error::NotFound(_))));
}

#[tokio::test]
async fn kill_stops_the_process() {
    let d = tempfile::tempdir().unwrap();
    let sleeper = if cfg!(windows) { "ping -n 30 127.0.0.1 >nul" } else { "exec sleep 30" };
    let mut g = start(plan(&[sleeper], d.path(), &[], fast())).await.unwrap();
    let mut rx = g.events().unwrap();
    let t = Instant::now();
    g.kill().await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(15));
    let mut last = None;
    while let Some(e) = rx.recv().await {
        last = Some(e);
    }
    assert!(matches!(last, Some(LaunchEvent::Exited { .. })), "{last:?}");
}

/// P1 : arrêter le jeu arrête aussi ses descendants (groupe de processus), même s'ils ignorent `SIGTERM`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn kill_stops_descendants_too() {
    fn alive(pid: &str) -> bool {
        // Zombie (`Z`) : déjà mort, en attente d'être ramassé par init.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|st| st.rsplit(')').next().is_some_and(|r| !r.trim_start().starts_with('Z')))
    }
    for graceful in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let pidfile = d.path().join("child.pid");
        let script = format!("sh -c 'trap \"\" TERM; sleep 60' & echo $! > {}; wait", pidfile.display());
        let g = start(plan(&[&script], d.path(), &[], fast())).await.unwrap();
        let t = Instant::now();
        let child = loop {
            if let Some(p) =
                std::fs::read_to_string(&pidfile).ok().map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
            {
                break p;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "le petit-enfant n'a pas démarré");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(alive(&child));
        if graceful {
            g.kill().await.unwrap();
        } else {
            g.kill_now().await;
        }
        let t = Instant::now();
        while alive(&child) && t.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!alive(&child), "descendant {child} encore vivant (arrêt propre : {graceful})");
    }
}

#[tokio::test]
async fn drop_kills_the_process() {
    let d = tempfile::tempdir().unwrap();
    let sleeper = if cfg!(windows) { "ping -n 30 127.0.0.1 >nul" } else { "exec sleep 30" };
    let mut g = start(plan(&[sleeper], d.path(), &[], fast())).await.unwrap();
    let mut rx = g.events().unwrap();
    drop(g);
    let r = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(e) = rx.recv().await {
            if matches!(e, LaunchEvent::Exited { .. } | LaunchEvent::Failed { .. }) {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(r, Ok(true));
}

#[tokio::test]
async fn token_is_masked_in_log_and_events() {
    let d = tempfile::tempdir().unwrap();
    let mut g = start(plan(
        &["echo tok=SECRET-TOKEN-123", "echo SECRET-TOKEN-123 1>&2", "exit 0"],
        d.path(),
        &["SECRET-TOKEN-123"],
        fast(),
    ))
    .await
    .unwrap();
    let evs = collect(&mut g).await;
    let log = std::fs::read_to_string(d.path().join("logs/latest.log")).unwrap();
    assert!(!log.contains("SECRET-TOKEN-123"), "{log}");
    assert!(log.contains("tok=***"));
    for e in evs {
        if let LaunchEvent::Output(l) = e {
            assert!(!l.contains("SECRET-TOKEN-123"));
        }
    }
}

#[tokio::test]
async fn log_size_is_bounded_with_rotation() {
    let d = tempfile::tempdir().unwrap();
    let echoes: Vec<String> = (0..60).map(|i| format!("echo ligne-numero-{i:03}-remplissage-remplissage")).collect();
    let mut lines: Vec<&str> = echoes.iter().map(String::as_str).collect();
    lines.push("exit 0");
    let opts = RunOptions { max_log_bytes: 512, ..fast() };
    let mut g = start(plan(&lines, d.path(), &[], opts)).await.unwrap();
    collect(&mut g).await;
    let log = d.path().join("logs/latest.log");
    let size = std::fs::metadata(&log).unwrap().len();
    assert!(size <= 512, "{size}");
    assert!(d.path().join("logs/latest.log.old").exists());
    assert!(std::fs::read_to_string(&log).unwrap().contains("ligne-numero-059"));
}

#[tokio::test]
async fn state_stream_follows_contract() {
    let d = tempfile::tempdir().unwrap();
    let g = start(plan(&["echo hi", "exit 0"], d.path(), &[], fast())).await.unwrap();
    let states: Vec<LaunchStateEvent> = launch_state_stream("inst-1", g).collect().await;
    let kinds: Vec<LaunchPhase> = states.iter().map(|s| s.state).collect();
    assert_eq!(kinds, vec![LaunchPhase::Preparing, LaunchPhase::Running, LaunchPhase::Exited]);
    assert!(states.iter().all(|s| s.id == "inst-1"));
    let json = serde_json::to_value(&states[0]).unwrap();
    assert_eq!(json, serde_json::json!({"id": "inst-1", "state": "preparing"}));
}

#[tokio::test]
async fn state_stream_reports_failure() {
    let d = tempfile::tempdir().unwrap();
    let g = start(plan(&["exit 3"], d.path(), &[], fast())).await.unwrap();
    let states: Vec<LaunchStateEvent> = launch_state_stream("x", g).collect().await;
    let last = states.last().unwrap();
    assert_eq!(last.state, LaunchPhase::Failed);
    assert!(last.message.as_deref().unwrap().contains("code 3"));
}
