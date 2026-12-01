//! Échantillonnage des fenêtres du jeu.

use super::reads::{framed, on_screen, rect, style, visible, windows_of};
use super::Sampler;
use std::time::Instant;

/// Echantillonne en continu (toutes les ~0,5 ms, sur un fil a part) les fenetres de classe `class` du processus `pid` et retient
/// tout instant ou l'une d'elles est a la fois VISIBLE, A L'ECRAN et AVEC SON CADRE : c'est la fenetre de jeu autonome que le joueur
/// ne doit jamais apercevoir tant que le jeu est dans la Scene.
///
/// `strict` (lancement cache) : la fenetre ne doit se voir QUE posee, sans cadre, exactement sur `zone` ; tout autre instant ou
/// elle est visible a l'ecran est retenu.
impl Sampler {
    pub fn start(pid: u32, class: &str) -> Sampler {
        Self::run(pid, class, None)
    }

    pub fn strict(pid: u32, class: &str, zone: (i32, i32, i32, i32)) -> Sampler {
        Self::run(pid, class, Some(zone))
    }

    fn run(pid: u32, class: &str, zone: Option<(i32, i32, i32, i32)>) -> Sampler {
        let class = class.to_string();
        Sampler::spawn(move || {
            move |t0: Instant, seen: &mut Vec<String>| {
                for h in windows_of(pid, &class) {
                    // lectures non atomiques : un etat fautif n'est retenu que s'il se relit a l'identique
                    let bad =
                        |h: isize| visible(h) && on_screen(h) && (framed(h) || zone.is_some_and(|z| rect(h) != z));
                    if bad(h) && bad(h) {
                        seen.push(format!(
                            "+{} ms : fenetre {h:#x} visible en {:?}, style {:#x}",
                            t0.elapsed().as_millis(),
                            rect(h),
                            style(h)
                        ));
                    }
                }
            }
        })
    }
}
