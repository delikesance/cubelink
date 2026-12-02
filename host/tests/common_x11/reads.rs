//! Lectures X11 : existence, rectangle, parent, focus.

use super::{atom, x};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;

pub fn exists(w: u32) -> bool {
    x().0.get_window_attributes(w).ok().and_then(|c| c.reply().ok()).is_some()
}

/// Affichee ET tous ses ancetres aussi : ce que le joueur voit.
pub fn visible(w: u32) -> bool {
    x().0.get_window_attributes(w).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE)
}

/// Son propre drapeau « affichee » (un ancetre cache la rend invisible sans changer cela).
pub fn mapped(w: u32) -> bool {
    x().0.get_window_attributes(w).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state != MapState::UNMAPPED)
}

pub fn parent_of(w: u32) -> u32 {
    x().0.query_tree(w).ok().and_then(|c| c.reply().ok()).map_or(0, |t| t.parent)
}

/// Rectangle ecran (x, y, largeur, hauteur).
pub fn rect(w: u32) -> (i32, i32, i32, i32) {
    let (c, root) = x();
    let g = c.get_geometry(w).unwrap().reply().unwrap();
    let t = c.translate_coordinates(w, *root, 0, 0).unwrap().reply().unwrap();
    (t.dst_x as i32, t.dst_y as i32, g.width as i32, g.height as i32)
}

/// Taille propre (largeur, hauteur), sans position.
pub fn size(w: u32) -> (i32, i32) {
    let g = x().0.get_geometry(w).unwrap().reply().unwrap();
    (g.width as i32, g.height as i32)
}

/// La fenetre touche l'ecran (une fenetre garee en -32000 n'y touche pas).
pub fn on_screen(w: u32) -> bool {
    let (x0, y0, w0, h0) = rect(w);
    let g = x().0.get_geometry(x().1).unwrap().reply().unwrap();
    x0 < g.width as i32 && y0 < g.height as i32 && x0 + w0 > 0 && y0 + h0 > 0
}

fn prop_len(w: u32, name: &str) -> usize {
    x().0.get_property(false, w, atom(name), AtomEnum::ANY, 0, 8).unwrap().reply().map_or(0, |r| r.value_len as usize)
}

pub fn class_of(w: u32) -> String {
    let r = x().0.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).ok().and_then(|c| c.reply().ok());
    r.map(|r| String::from_utf8_lossy(&r.value).split('\0').nth(1).unwrap_or("").to_string()).unwrap_or_default()
}

fn pid_prop(w: u32) -> Option<u32> {
    let r = x().0.get_property(false, w, atom("_NET_WM_PID"), AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
    let v = r.value32()?.next();
    v
}

/// Fenetres (a tout niveau de l'arbre : une fenetre adoptee n'est plus une fille de la racine) de classe `class` du processus `pid`.
pub fn windows_of(pid: u32, class: &str) -> Vec<u32> {
    fn walk(w: u32, out: &mut Vec<u32>) {
        if let Some(t) = x().0.query_tree(w).ok().and_then(|c| c.reply().ok()) {
            for c in t.children {
                out.push(c);
                walk(c, out);
            }
        }
    }
    let mut all = Vec::new();
    walk(x().1, &mut all);
    all.into_iter().filter(|w| pid_prop(*w) == Some(pid) && class_of(*w) == class).collect()
}

/// La scene (sous-fenetre du launcher) et le rideau de l'hote de CE processus.
pub fn stage() -> u32 {
    *windows_of(std::process::id(), "CubelinkStage").first().expect("scene introuvable")
}

pub fn curtain() -> u32 {
    *windows_of(std::process::id(), "CubelinkCurtain").first().expect("fenetre du rideau introuvable")
}

/// Donne le focus clavier a `w` (avec un gestionnaire de fenetres, le focus a un sens : le rideau ne se ferme que si le launcher
/// est la fenetre active).
pub fn give_focus(w: u32) {
    let (c, _) = x();
    c.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME).unwrap();
    c.flush().unwrap();
}

/// Fenetre qui a le focus clavier (0 : aucune, 1 : `PointerRoot`).
pub fn focus() -> u32 {
    x().0.get_input_focus().unwrap().reply().unwrap().focus
}

/// La fenetre est telle qu'un joueur la retrouve apres un repli : fenetre du bureau (fille de la racine), affichee, a l'ecran, sans
/// marque de repli transitoire. (Le cadre et la barre des taches sont l'affaire du gestionnaire de fenetres : sans lui, non verifiables.)
#[track_caller]
pub fn assert_given_back(w: u32) {
    assert!(exists(w), "la fenetre rendue n'existe plus");
    assert_eq!(parent_of(w), x().1, "fenetre rendue pas sur le bureau");
    assert!(visible(w), "fenetre rendue invisible");
    assert!(on_screen(w), "fenetre rendue hors ecran : {:?}", rect(w));
    assert_eq!(prop_len(w, "WM_TRANSIENT_FOR"), 0, "fenetre rendue encore transitoire");
    assert_eq!(prop_len(w, "_MOTIF_WM_HINTS"), 0, "fenetre rendue encore sans decoration");
}
