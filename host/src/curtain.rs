//! Rideau de chargement GRAND PUBLIC, dans la D.A. du launcher (tokens.css) : le logo, le nom du modpack, UNE barre qui dit
//! vraiment ou on en est, une phrase simple. Aucun detail technique. Rendu logiciel sans systeme (testable en PNG).
//!
//! Choix UX : barre determinee et monotone ; la phrase explique l'attente ; mise en page stable (emplacements reserves) ;
//! deux mouvements discrets seulement (le morceau du logo flotte, un reflet traverse la barre) ; `calm` les fige.

use ab_glyph::FontRef;
use tiny_skia::{Mask, Pixmap};

mod assets;
mod draw;
mod frame;
mod layout;
mod logo;
mod output;
mod render;
mod text;

use assets::{
    BODY, BODY_SLAB, BODY_SLAB_SMALL, GROTESK, INTER, INTER_SEMI, PIECE, PIECE_SLAB, PIECE_SLAB_SMALL, PIECE_SMALL,
};
use draw::svg_path;
pub use frame::{Frame, Model};
pub use output::{bgra_into_slice, to_bgra, to_bgra_into};

/// Chemins du logo, analyses une seule fois.
struct LogoPaths {
    body: Option<tiny_skia::Path>,
    piece: Option<tiny_skia::Path>,
    body_slab: Option<tiny_skia::Path>,
    piece_slab: Option<tiny_skia::Path>,
    body_slab_small: Option<tiny_skia::Path>,
    piece_small: Option<tiny_skia::Path>,
    piece_slab_small: Option<tiny_skia::Path>,
}

/// Ce qui determine la couche statique d'une image (tout sauf la barre, le pourcentage et le morceau du logo).
#[derive(PartialEq)]
struct BaseKey {
    w: u32,
    h: u32,
    scale: u32,
    card: u32,
    title: String,
    caption: String,
    sentence: String,
    note: Option<String>,
}

/// Rectangle de pixels [x0, x1) x [y0, y1).
#[derive(Clone, Copy)]
struct Rect4 {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

/// Mise en page d'une image (en pixels).
struct Geo {
    s: f32,
    a: f32,
    x0: f32,
    bw: f32,
    bh: f32,
    bar_y: f32,
    line_y: f32,
    logo_x: f32,
    logo_y: f32,
    logo_w: f32,
    piece_rect: Rect4,
    bar_rect: Rect4,
    pct_rect: Rect4,
}

pub struct Curtain {
    inter: FontRef<'static>,
    semi: FontRef<'static>,
    grotesk: FontRef<'static>,
    bg: Option<Pixmap>,
    bg_key: (u32, u32),
    paths: LogoPaths,
    /// Couche statique (fond, corps du logo, textes, piste de la barre) et image courante (= couche + parties animees).
    base: Option<Pixmap>,
    base_key: Option<BaseKey>,
    scene: Option<Pixmap>,
    /// Image avec panneaux (cover < 1), reutilisee.
    out: Option<Pixmap>,
    mask: Option<Mask>,
}

impl Default for Curtain {
    fn default() -> Self {
        Self::new()
    }
}

impl Curtain {
    pub fn new() -> Curtain {
        Curtain {
            inter: FontRef::try_from_slice(INTER).expect("Inter"),
            semi: FontRef::try_from_slice(INTER_SEMI).expect("Inter SemiBold"),
            grotesk: FontRef::try_from_slice(GROTESK).expect("Space Grotesk"),
            bg: None,
            bg_key: (0, 0),
            paths: LogoPaths {
                body: svg_path(BODY),
                piece: svg_path(PIECE),
                body_slab: svg_path(BODY_SLAB),
                piece_slab: svg_path(PIECE_SLAB),
                body_slab_small: svg_path(BODY_SLAB_SMALL),
                piece_small: svg_path(PIECE_SMALL),
                piece_slab_small: svg_path(PIECE_SLAB_SMALL),
            },
            base: None,
            base_key: None,
            scene: None,
            out: None,
            mask: None,
        }
    }
}
