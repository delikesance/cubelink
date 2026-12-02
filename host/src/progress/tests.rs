use super::*;
use std::time::Duration;

fn feed(t: &mut Tracker, lines: &[&str]) {
    for l in lines {
        t.feed_line(l);
    }
}

#[test]
fn neoforge_phases_and_counters() {
    let mut t = Tracker::new(147, None);
    assert_eq!(t.phase(), Phase::Java);
    feed(&mut t, &[
            "[03:24:18.758] [main/INFO] [loading.moddiscovery.ModDiscoverer/SCAN]: Found mod file \"actuallyadditions-1.3.26+mc1.21.1.jar\" [locator: {mods folder locator}]",
            "[03:24:18.788] [main/INFO] [loading.moddiscovery.ModDiscoverer/SCAN]: Found mod file \"ae2wtlib-19.5.1.jar\" [locator: {mods folder locator}]",
        ]);
    assert_eq!(t.phase(), Phase::Scan);
    let s = t.snapshot();
    assert_eq!(s.detail.as_deref(), Some("2 / 147"));
    assert_eq!(s.activity.as_deref(), Some("ae2wtlib-19.5.1.jar"));
    feed(&mut t, &["[03:24:24.898] [main/WARN] [mixin/]: Reference map 'balm.refmap.json' for balm.mixins.json could not be read."]);
    assert_eq!(t.phase(), Phase::Mixin);
    feed(
        &mut t,
        &["[03:24:34] [pool-19-thread-1/INFO] [minecraft/Bootstrap]: Vanilla bootstrap took 4238 milliseconds"],
    );
    assert_eq!(t.phase(), Phase::Bootstrap);
    feed(&mut t, &["[03:24:36] [modloading-worker-0/INFO] [sfm/]: Registered bus=MOD"]);
    assert_eq!(t.phase(), Phase::ModLoad);
    // une ligne « mixin » tardive ne fait pas reculer
    feed(&mut t, &["[03:24:26.815] [main/INFO] [Colorful Hearts/]: Applying mixin X as mod appleskin is present."]);
    assert_eq!(t.phase(), Phase::ModLoad);
    feed(
        &mut t,
        &["[03:24:56] [Render thread/INFO] [minecraft/ReloadableResourceManager]: Reloading ResourceManager: vanilla"],
    );
    assert_eq!(t.phase(), Phase::Resources);
    feed(&mut t, &["[03:25:07] [Render thread/INFO] [minecraft/TextureAtlas]: Created: 8192x8192x4 minecraft:textures/atlas/blocks.png-atlas"]);
    assert_eq!(t.phase(), Phase::Textures);
    assert_eq!(t.snapshot().detail.as_deref(), Some("1 atlas"));
}

#[test]
fn world_launch_tracks_spawn_area_and_join() {
    let mut t = Tracker::new(0, None);
    t.feed_line("[04:01:13] [Render thread/INFO]: Reloading ResourceManager: vanilla");
    t.feed_line("[04:01:13] [Render thread/INFO]: Created: 1024x1024x0 minecraft:textures/atlas/gui.png-atlas");
    assert_eq!(t.phase(), Phase::Textures);
    assert!(t.snapshot().stages.iter().all(|s| s.phase != Phase::World));
    t.feed_line("[04:01:13] [Server thread/INFO]: Preparing spawn area: 16%");
    assert_eq!(t.phase(), Phase::World);
    let s = t.snapshot();
    assert_eq!(s.detail.as_deref(), Some("Zone de départ : 16 %"));
    assert!(s.stages.iter().any(|x| x.phase == Phase::World && x.current));
    t.feed_line("[04:01:14] [Server thread/INFO]: System chat: Testeur joined the game");
    assert_eq!(t.phase(), Phase::Ready);
}

/// Lignes reelles d'un lancement Linux (logs/test/latest.log) : le WARN SDL repete ne repousse pas la quietude, et analyser une
/// ligne en silence donne la meme etape / le meme detail que `feed_line` (les journaux Windows passent par `feed_line`, inchange).
#[test]
fn repeated_sdl_warning_does_not_reset_quiet() {
    let real = [
        "[20:33:30] [Render thread/INFO]: Backend library: LWJGL version 3.4.3",
        "[20:33:31] [Render thread/INFO]: Reloading ResourceManager: vanilla",
        "[20:33:31] [Render thread/INFO]: Created: 1024x1024x0 minecraft:textures/atlas/gui.png-atlas",
    ];
    let warn = "[20:33:32] [Render thread/WARN]: Failed to synchronize SDL window: ";
    let (mut a, mut b) = (Tracker::new(0, None), Tracker::new(0, None));
    for l in real {
        a.feed_line(l);
        b.feed_line(l);
    }
    a.feed_line(warn);
    b.feed_line(warn);
    assert_eq!((a.phase(), a.snapshot().detail), (b.phase(), b.snapshot().detail));
    a.window_shown();
    b.window_shown();
    std::thread::sleep(Duration::from_millis(60));
    for _ in 0..20 {
        a.feed_line_quiet(warn); // bruit : la quietude court toujours
        b.feed_line(warn); // activite : elle repart de zero
    }
    assert!(a.looks_ready(Duration::from_millis(50)), "le bruit repete ne doit pas empecher la quietude");
    assert!(!b.looks_ready(Duration::from_millis(50)));
    assert!(a.silent_for() >= Duration::from_millis(50));
}

#[test]
fn fabric_loading_n_mods_sets_total() {
    let mut t = Tracker::new(147, None);
    feed(&mut t, &["[03:25:28] [main/INFO]: Loading 147 mods:"]);
    assert_eq!(t.phase(), Phase::Scan);
    assert_eq!(t.snapshot().detail.as_deref(), Some("147 / 147"));
    feed(
        &mut t,
        &[
            "[03:25:35] [Render thread/INFO]: Setting user: Gelo__",
            "[03:25:37] [Render thread/INFO]: Backend library: LWJGL version 3.4.3",
        ],
    );
    assert_eq!(t.phase(), Phase::Window);
}

#[test]
fn vanilla_hides_mod_stages_and_never_regresses() {
    let mut t = Tracker::new(0, None);
    let s = t.snapshot();
    assert!(s.stages.iter().all(|x| !x.phase.modded_only()));
    assert!(s.first_run && s.remaining.is_none());
    let mut last = 0.0;
    for _ in 0..50 {
        let f = t.snapshot().fraction;
        assert!(f >= last);
        last = f;
    }
    t.mark_ready();
    assert_eq!(t.snapshot().fraction, 1.0);
}

#[test]
fn closer_follows_real_shutdown_lines() {
    let mut c = Closer::new();
    assert_eq!(c.phase(), ClosePhase::Ask);
    c.feed_line("[10:00:00] [Render thread/INFO]: Stopping!");
    assert_eq!(c.phase(), ClosePhase::Quit);
    c.feed_line("[10:00:01] [Server thread/INFO]: Stopping server");
    assert_eq!(c.phase(), ClosePhase::Quit);
    c.feed_line("[10:00:01] [Server thread/INFO]: Saving players");
    assert_eq!(c.phase(), ClosePhase::Save);
    c.feed_line("[10:00:02] [Server thread/INFO]: Saving worlds");
    c.feed_line("[10:00:03] [Server thread/INFO]: ThreadedAnvilChunkStorage: All dimensions are saved");
    assert_eq!(c.phase(), ClosePhase::Exit);
    let s = c.snapshot();
    assert!(s.closing && s.stages.len() == 4 && s.stages[0].done && s.stages[3].current);
    c.mark_exited();
    let s = c.snapshot();
    assert!(s.stages.iter().all(|x| x.done));
}

#[test]
fn ready_marker_and_profile_roundtrip() {
    let mut t = Tracker::new(10, None);
    feed(&mut t, &["[x] [Render thread/INFO]: [STDOUT]: [Cubelink] READY title"]);
    assert_eq!(t.phase(), Phase::Ready);
    let p = t.finish_profile();
    assert_eq!(p.runs, 1);
    let t2 = Tracker::new(10, Some(p));
    let mut t2 = t2;
    assert!(!t2.snapshot().first_run || t2.snapshot().remaining.is_none());
}

// lignes COPIEES du journal reel d'un lancement (Minecraft 26.3, LWJGL 3.4.3 / SDL 3, XWayland) ou l'avertissement SDL
// revenait ~10 fois par seconde apres le dernier message utile
const SPAM: &str = "[20:33:35] [Render thread/WARN]: Failed to synchronize SDL window: ";
const SPAM_NEXT_SECOND: &str = "[20:33:36] [Render thread/WARN]: Failed to synchronize SDL window: ";
const RELOAD: &str = "[20:33:32] [Render thread/INFO]: Reloading ResourceManager: vanilla, vanilla";
const SOUND: &str = "[20:33:34] [Render thread/INFO]: Sound engine started";
const ATLAS: &str = "[20:33:34] [Render thread/INFO]: Created: 1024x1024x0 minecraft:textures/atlas/gui.png-atlas";

#[test]
fn horodatage_retire() {
    assert_eq!(line_body(SPAM), "[Render thread/WARN]: Failed to synchronize SDL window:");
    assert_eq!(line_body("sans horodatage  "), "sans horodatage");
    assert_eq!(line_body("[Cubelink] READY"), "[Cubelink] READY");
}

#[test]
fn le_bruit_sdl_repete_ne_repousse_pas_la_quietude() {
    let (mut t, mut last) = (Tracker::new(0, None), None);
    for l in [RELOAD, SOUND, ATLAS] {
        assert!(!feed_tracker(&mut t, &mut last, l), "ligne utile prise pour du bruit : {l}");
    }
    t.window_shown();
    std::thread::sleep(Duration::from_millis(300));
    // le jeu se plaint en boucle, une ligne « nouvelle » (horodatage) a chaque seconde : ce n'est pas de l'activite
    for l in [SPAM, SPAM, SPAM_NEXT_SECOND, SPAM_NEXT_SECOND] {
        assert!(feed_tracker(&mut t, &mut last, l));
    }
    assert!(t.looks_ready(Duration::from_millis(200)), "le bruit a repousse la quietude");
    assert!(t.silent_for() >= Duration::from_millis(300));
}

#[test]
fn une_ligne_utile_repousse_la_quietude() {
    let (mut t, mut last) = (Tracker::new(0, None), None);
    for l in [RELOAD, SOUND, ATLAS] {
        feed_tracker(&mut t, &mut last, l);
    }
    t.window_shown();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !feed_tracker(&mut t, &mut last, "[20:33:37] [Render thread/INFO]: Narrator loaded"),
        "une vraie ligne n'est pas du bruit"
    );
    assert!(!t.looks_ready(Duration::from_millis(200)), "une ligne utile doit relancer la quietude");
}

#[test]
fn une_ligne_identique_a_la_precedente_est_du_bruit_pas_la_premiere() {
    assert!(!is_noise("a", None));
    assert!(!is_noise("a", Some("b")));
    assert!(is_noise("a", Some("a")));
    assert!(is_noise("[Render thread/WARN]: Failed to synchronize SDL window:", None));
}
