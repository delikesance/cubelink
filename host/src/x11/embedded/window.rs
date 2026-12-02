//! Création de la fenêtre de la Scène et placement.

use super::super::util::{self, clamp16, clamp_u16, Atoms};
use super::super::{dbg, Shared};
use x11rb::connection::Connection;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

/// Fenetre du jeu telle qu'elle etait avant d'etre touchee : de quoi la rendre.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Origin {
    /// `(x, y, largeur, hauteur)` en coordonnees ecran.
    pub rect: (i32, i32, i32, i32),
    /// Rattachee par le repli `WM_TRANSIENT_FOR` (le reparentage a ete refuse).
    pub transient: bool,
}

/// Une fenetre a rendre au jeu ; `main` : LA fenetre du jeu (toujours montree).
pub(crate) struct Returned {
    pub win: u32,
    pub origin: Origin,
    pub main: bool,
}

pub(crate) struct Made {
    pub stage: u32,
    pub curtain: u32,
    pub gc: u32,
    pub depth: u8,
}

fn set_ident(c: &impl Connection, a: &Atoms, win: u32, class: &str) -> Result<(), String> {
    let cls = format!("{}\0{class}\0", class.to_lowercase());
    c.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, cls.as_bytes())
        .map_err(|e| e.to_string())?;
    c.change_property32(PropMode::REPLACE, win, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Cree la scene (fille de `parent`, depuis la visual de la racine : le jeu en vient) et le rideau.
pub(crate) fn create(c: &impl Connection, a: &Atoms, screen: &Screen, parent: u32) -> Result<Made, String> {
    let e = |e: x11rb::errors::ConnectionError| format!("creation des fenetres de la Scene : {e}");
    let stage = c.generate_id().map_err(|e| e.to_string())?;
    let aux =
        CreateWindowAux::new().background_pixel(screen.black_pixel).border_pixel(0).colormap(screen.default_colormap);
    c.create_window(
        screen.root_depth,
        stage,
        parent,
        0,
        0,
        10,
        10,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &aux,
    )
    .map_err(e)?;
    set_ident(c, a, stage, "CubelinkStage")?;
    // rideau : visual 32 bits (ARGB) si le serveur en offre une, sinon celle de la racine (sans transparence)
    let argb = screen
        .allowed_depths
        .iter()
        .filter(|d| d.depth == 32)
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.class == VisualClass::TRUE_COLOR)
        .map(|v| v.visual_id);
    let curtain = c.generate_id().map_err(|e| e.to_string())?;
    let (depth, visual, cmap) = match argb {
        Some(v) => {
            let cmap = c.generate_id().map_err(|e| e.to_string())?;
            c.create_colormap(ColormapAlloc::NONE, cmap, screen.root, v).map_err(e)?;
            (32, v, cmap)
        }
        None => (screen.root_depth, screen.root_visual, screen.default_colormap),
    };
    let aux = CreateWindowAux::new()
        .background_pixel(if argb.is_some() { 0 } else { screen.black_pixel })
        .border_pixel(0)
        .colormap(cmap)
        .override_redirect(1);
    c.create_window(depth, curtain, screen.root, 0, 0, 10, 10, 0, WindowClass::INPUT_OUTPUT, visual, &aux)
        .map_err(e)?;
    set_ident(c, a, curtain, "CubelinkCurtain")?;
    // la souris traverse le rideau : region d'entree vide (sans l'extension, il reste cliquable)
    if let Err(e) = shape::rectangles(c, shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, curtain, 0, 0, &[])
        .map_err(|e| e.to_string())
        .and_then(|k| k.check().map_err(|e| e.to_string()))
    {
        dbg(&format!("region d'entree du rideau non posee ({e}) : il captera la souris"));
    }
    let gc = c.generate_id().map_err(|e| e.to_string())?;
    c.create_gc(gc, curtain, &CreateGCAux::new()).map_err(e)?;
    c.flush().map_err(|e| e.to_string())?;
    Ok(Made { stage, curtain, gc, depth })
}

/// Zone de jeu `view` (coordonnees client du launcher) en coordonnees ecran ; `None` si le launcher n'est pas visible ou la zone vide.
pub(crate) fn to_screen(s: &Shared, view: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (x, y, w, h) = view;
    if w <= 0 || h <= 0 || !util::is_viewable(&s.conn, s.parent) {
        return None;
    }
    let (px, py) = util::position_in(&s.conn, s.parent, s.root)?;
    Some((px + x, py + y, w, h))
}

pub(super) fn place(s: &Shared, win: u32, r: (i32, i32, i32, i32)) {
    let aux = ConfigureWindowAux::new()
        .x(clamp16(r.0) as i32)
        .y(clamp16(r.1) as i32)
        .width(clamp_u16(r.2) as u32)
        .height(clamp_u16(r.3) as u32);
    let _ = s.conn.configure_window(win, &aux);
}

pub(super) fn raise(s: &Shared, win: u32) {
    let _ = s.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
}
