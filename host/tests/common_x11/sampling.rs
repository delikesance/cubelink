//! Échantillonnage des fenêtres du jeu.

use super::Sampler;
use std::time::Instant;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

/// Echantillonne en continu (toutes les ~0,5 ms, sur un fil et une connexion a part) les fenetres du processus `pid` qui sont des
/// enfants DIRECTS de la racine et de classe `class` : tout instant ou l'une d'elles est VISIBLE est une fenetre de jeu autonome
/// que le joueur ne doit jamais apercevoir tant que le jeu est dans la Scene.
impl Sampler {
    pub fn start(pid: u32, class: &str) -> Sampler {
        let class = class.to_string();
        Sampler::spawn(move || {
            let (c, n) = RustConnection::connect(None).expect("connexion de l'echantillonneur");
            let root = c.setup().roots[n].root;
            let pid_atom = c.intern_atom(false, b"_NET_WM_PID").unwrap().reply().unwrap().atom;
            move |t0: Instant, seen: &mut Vec<String>| {
                let kids = c.query_tree(root).unwrap().reply().unwrap().children;
                for w in kids {
                    let Some(p) = c
                        .get_property(false, w, pid_atom, AtomEnum::CARDINAL, 0, 1)
                        .ok()
                        .and_then(|k| k.reply().ok())
                        .and_then(|r| r.value32().and_then(|mut v| v.next()))
                    else {
                        continue;
                    };
                    let cls = c
                        .get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
                        .ok()
                        .and_then(|k| k.reply().ok())
                        .map(|r| String::from_utf8_lossy(&r.value).split('\0').nth(1).unwrap_or("").to_string());
                    if p != pid || cls.as_deref() != Some(class.as_str()) {
                        continue;
                    }
                    if c.get_window_attributes(w)
                        .ok()
                        .and_then(|k| k.reply().ok())
                        .is_some_and(|a| a.map_state == MapState::VIEWABLE)
                    {
                        seen.push(format!("+{} ms : fenetre {w:#x} visible sur la racine", t0.elapsed().as_millis()));
                    }
                }
            }
        })
    }
}
