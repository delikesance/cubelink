//! Gestionnaires de fenêtres de test : marque, vrai gestionnaire, faux gestionnaire.

use super::launcher::wait_until;
use super::reads::visible;
use super::{atom, x};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Pose `_NET_SUPPORTING_WM_CHECK` sur la racine (un gestionnaire de fenetres SIMULE : `GameHost::embed` prend alors le chemin
/// transitoire) et la retire a la fin, meme en cas d'echec. A creer APRES `available()` et AVANT `GameHost::embed`.
pub struct FakeWmMark;

impl FakeWmMark {
    pub fn set(check_window: u32) -> FakeWmMark {
        let (c, root) = x();
        c.change_property32(
            PropMode::REPLACE,
            *root,
            atom("_NET_SUPPORTING_WM_CHECK"),
            AtomEnum::WINDOW,
            &[check_window],
        )
        .unwrap();
        c.flush().unwrap();
        FakeWmMark
    }
}

impl Drop for FakeWmMark {
    fn drop(&mut self) {
        let (c, root) = x();
        let _ = c.delete_property(*root, atom("_NET_SUPPORTING_WM_CHECK"));
        let _ = c.flush();
    }
}

fn root_has_wm() -> bool {
    let (c, root) = x();
    c.get_property(false, *root, atom("_NET_SUPPORTING_WM_CHECK"), AtomEnum::WINDOW, 0, 1)
        .unwrap()
        .reply()
        .is_ok_and(|r| r.value_len > 0)
}

/// Un vrai gestionnaire de fenetres leger (`openbox`) lance sur le serveur de test. TUE a la fin du test (meme en cas d'echec) et
/// la marque `_NET_SUPPORTING_WM_CHECK` retiree : sinon les tests suivants du meme serveur s'ignoreraient en silence.
pub struct RealWm {
    child: Child,
}

impl RealWm {
    /// `None` (avec un message) si `openbox` est introuvable : le test se retire. Avec `CUBELINK_REQUIRE_WM=1` (CI), c'est un echec.
    /// A appeler apres `available()` (jamais de gestionnaire lance sur un bureau reel, ni a la place d'un autre).
    pub fn start() -> Option<RealWm> {
        let child = match Command::new("openbox")
            .arg("--sm-disable")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                assert!(
                    std::env::var_os("CUBELINK_REQUIRE_WM").is_none(),
                    "openbox introuvable alors que CUBELINK_REQUIRE_WM est pose : {e}"
                );
                eprintln!("test X11 openbox ignore : openbox introuvable ({e})");
                return None;
            }
        };
        let wm = RealWm { child };
        // Pret = il traite les `MapRequest` : sa propriete `_NET_SUPPORTING_WM_CHECK` est posee des le demarrage, mais une demande
        // d'affichage faite avant la fin de son initialisation est PERDUE (la fenetre ne serait jamais affichee). On le sonde donc avec
        // une fenetre jetable, affichee jusqu'a ce qu'elle le soit vraiment.
        wait_until("openbox annonce _NET_SUPPORTING_WM_CHECK", Duration::from_secs(10), root_has_wm);
        let (c, root) = x();
        let probe = c.generate_id().unwrap();
        c.create_window(0, probe, *root, 0, 0, 10, 10, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new())
            .unwrap();
        wait_until("openbox gere les fenetres", Duration::from_secs(10), || {
            c.map_window(probe).unwrap();
            c.flush().unwrap();
            std::thread::sleep(Duration::from_millis(150));
            let ok = visible(probe);
            if !ok {
                c.unmap_window(probe).unwrap();
            }
            ok
        });
        let _ = c.destroy_window(probe);
        let _ = c.flush();
        Some(wm)
    }
}

impl Drop for RealWm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let (c, root) = x();
        let _ = c.delete_property(*root, atom("_NET_SUPPORTING_WM_CHECK")); // openbox tue brutalement ne la retire pas toujours
        let _ = c.flush();
    }
}

/// Le test peut tourner ici : un serveur X11 nu est joignable. Sinon, affiche pourquoi et rend faux (le test doit alors rendre la main).
pub fn available() -> bool {
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("test X11 ignore : DISPLAY absent (lancer sous `xvfb-run -a`)");
        return false;
    }
    let Ok((c, n)) = RustConnection::connect(None) else {
        eprintln!("test X11 ignore : serveur X11 injoignable");
        return false;
    };
    if std::env::var_os("CUBELINK_X11_TESTS").is_some() {
        return true;
    }
    let root = c.setup().roots[n].root;
    let wm = c.intern_atom(false, b"_NET_SUPPORTING_WM_CHECK").unwrap().reply().unwrap().atom;
    let has_wm =
        c.get_property(false, root, wm, AtomEnum::WINDOW, 0, 1).unwrap().reply().is_ok_and(|r| r.value_len > 0);
    if has_wm {
        eprintln!("test X11 ignore : un gestionnaire de fenetres tourne (bureau reel ?) ; `xvfb-run -a` ou CUBELINK_X11_TESTS=1");
    }
    !has_wm
}

/// Faux gestionnaire de fenetres : SEUL a choisir `SubstructureRedirect` sur la racine (le serveur nu n'en a pas), il note les messages
/// clients `_NET_WM_STATE` (fenetre, action, atome) que le launcher lui adresse, sans rien en faire (sans vrai gestionnaire la
/// fenetre ne change pas de taille). Releve ses selections a l'arret : plus rien ne passe alors par lui (`MapRequest`...).
pub struct FakeWm {
    seen: Arc<Mutex<Vec<(u32, u32, u32)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeWm {
    pub fn start() -> FakeWm {
        let (seen, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        let (sink, flag) = (seen.clone(), stop.clone());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let (c, n) = RustConnection::connect(None).expect("connexion du faux gestionnaire");
            let root = c.setup().roots[n].root;
            let net_state = c.intern_atom(false, b"_NET_WM_STATE").unwrap().reply().unwrap().atom;
            c.change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY),
            )
            .unwrap()
            .check()
            .expect("SubstructureRedirect deja pris : un gestionnaire tourne");
            ready_tx.send(()).unwrap();
            while !flag.load(Ordering::Relaxed) {
                match c.poll_for_event() {
                    Ok(Some(x11rb::protocol::Event::ClientMessage(m))) if m.type_ == net_state && m.format == 32 => {
                        let d = m.data.as_data32();
                        sink.lock().unwrap().push((m.window, d[0], d[1]));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                    Err(_) => break,
                }
            }
            let _ = c.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT));
            let _ = c.flush();
        });
        ready_rx.recv().unwrap();
        FakeWm { seen, stop, thread: Some(thread) }
    }

    /// `(fenetre, action, atome)` des messages `_NET_WM_STATE` recus pour `win`, dans l'ordre (ceux du faux jeu, adresses a la meme
    /// racine, sont aussi vus : on filtre sur la fenetre).
    pub fn requests_for(&self, win: u32) -> Vec<(u32, u32, u32)> {
        self.seen.lock().unwrap().iter().copied().filter(|r| r.0 == win).collect()
    }

    /// Rend la racine (attend que la selection soit relevee).
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FakeWm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
