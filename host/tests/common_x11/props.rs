//! Propriétés, formes et pointeur.

use super::{atom, x};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;

/// Valeurs 32 bits d'une propriete de `win` (vide : absente).
pub fn card_prop(win: u32, name: &str) -> Vec<u32> {
    let r = x().0.get_property(false, win, atom(name), AtomEnum::CARDINAL, 0, 16).unwrap().reply().unwrap();
    r.value32().map(|v| v.collect()).unwrap_or_default()
}

/// Valeurs 32 bits d'une propriete de n'importe quel type (`ATOM`, `WINDOW`, `CARDINAL`...) ; vide : absente.
pub fn prop32_any(win: u32, name: &str) -> Vec<u32> {
    let r = x().0.get_property(false, win, atom(name), AtomEnum::ANY, 0, 64).unwrap().reply().unwrap();
    r.value32().map(|v| v.collect()).unwrap_or_default()
}

/// Atome nomme (`_NET_WM_STATE_SKIP_TASKBAR`...).
pub fn atom_named(name: &str) -> u32 {
    atom(name)
}

/// Rectangles de la region de DECOUPE (`SHAPE` bounding) d'une fenetre.
pub fn bounding_shape(win: u32) -> Vec<Rectangle> {
    use x11rb::protocol::shape;
    shape::get_rectangles(&x().0, win, shape::SK::BOUNDING).unwrap().reply().unwrap().rectangles
}

/// La fenetre a une forme `SHAPE` de decoupe (`bounding`) / de zone d'entree (`input`) : faux apres `shape::mask(None)`.
pub fn bounding_shaped(win: u32) -> bool {
    x11rb::protocol::shape::query_extents(&x().0, win).unwrap().reply().unwrap().bounding_shaped
}

pub fn input_shaped(win: u32) -> bool {
    x11rb::protocol::shape::query_extents(&x().0, win).unwrap().reply().unwrap().clip_shaped
}

/// Premiere valeur d'une propriete `CARDINAL` (0 : absente).
pub fn card1(win: u32, name: &str) -> u32 {
    card_prop(win, name).first().copied().unwrap_or(0)
}

/// Deplace la fenetre du launcher (sans gestionnaire de fenetres : la requete est executee telle quelle).
pub fn move_window(win: u32, xy: (i32, i32)) {
    let (c, _) = x();
    c.configure_window(win, &ConfigureWindowAux::new().x(xy.0).y(xy.1)).unwrap();
    c.flush().unwrap();
}

/// Rectangles de la region d'ENTREE (`SHAPE`) d'une fenetre.
pub fn input_shape(win: u32) -> Vec<Rectangle> {
    use x11rb::protocol::shape;
    shape::get_rectangles(&x().0, win, shape::SK::INPUT).unwrap().reply().unwrap().rectangles
}

/// Fenetre (fille directe de la racine) sous le pointeur apres l'avoir place en `(px, py)` (coordonnees ecran) : ce que la souris
/// atteindrait. Deplace le pointeur du serveur X de test (nu), jamais celui d'un bureau reel.
pub fn window_under_pointer(px: i16, py: i16) -> u32 {
    let (c, root) = x();
    c.warp_pointer(0u32, *root, 0, 0, 0, 0, px, py).unwrap();
    c.flush().unwrap();
    c.query_pointer(*root).unwrap().reply().unwrap().child
}

/// Comme `card_prop`, pour une propriete d'un type nomme (`WM_STATE`).
pub fn card_prop_typed(win: u32, name: &str, ty: &str) -> Vec<u32> {
    let r = x().0.get_property(false, win, atom(name), atom(ty), 0, 16).unwrap().reply().unwrap();
    r.value32().map(|v| v.collect()).unwrap_or_default()
}

/// Dispose deux moniteurs RandR cote a cote, `largeur` x `hauteur` chacun, en `(0, 0)` et `(largeur, 0)`, sur une racine qui
/// couvre les deux (2 x `largeur` de large). Rend leurs rectangles `(x, y, largeur, hauteur)`, ou `None` (avec un message) si le
/// serveur X11 de test ne sait pas le faire : le test se met alors en retrait, comme `available()`. A utiliser sur un serveur nu
/// (`xvfb-run -a`), qui est remis a zero quand le dernier client part : rien ne subsiste d'un test a l'autre.
pub fn two_monitors(width: u16, height: u16) -> Option<[(i32, i32, i32, i32); 2]> {
    use x11rb::connection::RequestConnection as _;
    use x11rb::protocol::randr;
    let (c, root) = x();
    let skip = |why: String| {
        assert!(
            std::env::var_os("CUBELINK_REQUIRE_MULTIHEAD").is_none(),
            "deux moniteurs impossibles alors que CUBELINK_REQUIRE_MULTIHEAD est pose : {why}"
        );
        eprintln!("test X11 multi-moniteurs ignore : {why}");
        None
    };
    if c.extension_information(randr::X11_EXTENSION_NAME).ok().flatten().is_none() {
        return skip("extension RandR absente".into());
    }
    let (mw, mh) = (u32::from(width) * 25 / 96, u32::from(height) * 25 / 96); // ~96 dpi, en millimetres
    let size = c.get_geometry(*root).unwrap().reply().unwrap();
    if size.width != width * 2 || size.height != height {
        let done =
            randr::set_screen_size(c, *root, width * 2, height, mw * 2, mh).ok().is_some_and(|k| k.check().is_ok());
        c.flush().unwrap();
        let now = c.get_geometry(*root).unwrap().reply().unwrap();
        if !done || (now.width, now.height) != (width * 2, height) {
            return skip(format!(
                "racine de {}x{} impossible a obtenir (lancer sous `xvfb-run -a -s \"-screen 0 {}x{}x24\"`)",
                width * 2,
                height,
                width * 2,
                height
            ));
        }
    }
    let mut out = [(0, 0, 0, 0); 2];
    for (i, name) in ["CUBELINK-TEST-A", "CUBELINK-TEST-B"].into_iter().enumerate() {
        let atom = c.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let info = randr::MonitorInfo {
            name: atom,
            primary: i == 0,
            automatic: false,
            x: i as i16 * width as i16,
            y: 0,
            width,
            height,
            width_in_millimeters: mw,
            height_in_millimeters: mh,
            outputs: Vec::new(),
        };
        if randr::set_monitor(c, *root, info).ok().is_none_or(|k| k.check().is_err()) {
            return skip("RandR 1.5 `SetMonitor` refuse par le serveur".into());
        }
        out[i] = (i as i32 * i32::from(width), 0, i32::from(width), i32::from(height));
    }
    c.flush().unwrap();
    Some(out)
}
