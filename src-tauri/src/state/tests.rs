mod quit_tests {
    use crate::state::QuitGate;

    #[test]
    fn fermeture_demandee_plus_aucun_jeu_ne_demarre() {
        let g = QuitGate::default();
        let pass = g.enter_spawn();
        assert!(pass.is_some() && g.spawning(), "hors fermeture : le jeu demarre");
        drop(pass);
        assert!(!g.spawning());
        assert!(!g.begin_quit(), "aucun demarrage engage : le launcher sort tout de suite");
        assert!(g.quitting());
        assert!(g.enter_spawn().is_none(), "fermeture demandee : pas de java derriere le launcher");
        assert!(!g.spawning(), "le refus ne retient pas la fermeture");
    }

    #[test]
    fn fermeture_pendant_le_demarrage_attend_puis_le_jeu_est_arrete() {
        let g = QuitGate::default();
        let pass = g.enter_spawn().expect("demarrage engage avant la fermeture");
        assert!(g.begin_quit(), "le launcher doit attendre la fin du demarrage");
        // le lanceur relit le drapeau une fois le processus cree : il l'arrete, puis rend la main
        assert!(g.quitting());
        drop(pass);
        assert!(!g.spawning(), "la fermeture peut se terminer");
    }
}

mod gc_tests {
    use crate::state::test_support::test_state;
    use core_lib::store::index::object_rel_path;
    use core_lib::store::link::link_into;
    use core_lib::types::{Loader, LoaderSpec};
    use std::time::Duration;

    fn put(st: &crate::state::AppState, seed: u8) -> (String, std::path::PathBuf) {
        let content = vec![seed; 4096];
        let sha = core_lib::store::hash::sha256_reader(&content[..]).unwrap();
        let rel = object_rel_path(&sha).unwrap();
        let p = st.paths.store.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &content).unwrap();
        st.store.insert(&sha, &rel, content.len() as u64).unwrap();
        (sha, p)
    }

    #[test]
    fn balayage_du_cache_apres_suppression_d_instance() {
        let dir = tempfile::tempdir().unwrap();
        let (st, _) = test_state(dir.path());
        let vanilla = || LoaderSpec { loader: Loader::Vanilla, version: String::new() };
        let (a, b) = (
            st.instances.create("A", "1.21.1", vanilla(), 2048).unwrap(),
            st.instances.create("B", "1.21.1", vanilla(), 2048).unwrap(),
        );
        let (sha_own, p_own) = put(&st, 1);
        let (sha_shared, p_shared) = put(&st, 2);
        link_into(&st.instances.game_dir(&a.id).unwrap(), "mods/own.jar", &p_own).unwrap();
        link_into(&st.instances.game_dir(&a.id).unwrap(), "mods/shared.jar", &p_shared).unwrap();
        link_into(&st.instances.game_dir(&b.id).unwrap(), "mods/shared.jar", &p_shared).unwrap();
        st.instances_delete(&a.id).unwrap();

        // Une instance qui se prépare : balayage sauté.
        *crate::state::lock(&st.game) = Some(b.id.clone());
        assert!(st.store_gc(Duration::ZERO).is_none());
        *crate::state::lock(&st.game) = None;
        // Un balayage déjà en cours : sauté aussi.
        st.store_gc_running.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(st.store_gc(Duration::ZERO).is_none());
        st.store_gc_running.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(p_own.exists());

        let r = st.store_gc(Duration::ZERO).expect("balayage exécuté");
        assert_eq!(r.removed, vec![sha_own.clone()]);
        assert!(!p_own.exists() && st.store.get(&sha_own).unwrap().is_none());
        assert!(p_shared.exists());
        assert_eq!(st.store.get(&sha_shared).unwrap().unwrap().refs, 1);
        assert!(!st.store_gc_running.load(std::sync::atomic::Ordering::SeqCst), "verrou relâché");
    }
}
