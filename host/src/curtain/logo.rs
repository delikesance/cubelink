//! Tracé du logo.

use super::assets::{ACCENT, ACCENT_EDGE, ACCENT_HOVER};
use super::draw::{col, paint};
use super::{Curtain, Geo};
use tiny_skia::{FillRule, LineCap, LineJoin, Pixmap, Stroke, Transform};

impl Curtain {
    /// Transformations du logo : (variante small, corps, morceau, trait). `width` px de large, haut-gauche en (x, y) ;
    /// `lift` = decalage du morceau (unites du logo).
    fn logo_xf(x: f32, y: f32, width: f32, lift: (f32, f32)) -> (bool, Transform, Transform, Stroke) {
        let small = width < 48.0;
        let k = width / 232.0; // cadre serre du composant : viewBox « 16 10 232 248 »
        let base = Transform::from_row(k, 0.0, 0.0, k, x - 16.0 * k, y - 10.0 * k).pre_translate(6.0, -12.0);
        let piece_t = base.pre_translate(lift.0, lift.1);
        let stroke = Stroke {
            width: if small { 10.0 } else { 12.0 },
            line_join: LineJoin::Round,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        (small, base, piece_t, stroke)
    }

    fn draw_shape(pm: &mut Pixmap, p: &Option<tiny_skia::Path>, c: [u8; 3], alpha: f32, t: Transform, stroke: &Stroke) {
        if let Some(p) = p {
            let pt = paint(col(c, alpha));
            pm.fill_path(p, &pt, FillRule::Winding, t, None);
            pm.stroke_path(p, &pt, stroke, t, None);
        }
    }

    /// Le logo p4-bloc, `width` px de large, haut-gauche en (x, y) ; `lift` = decalage du morceau (unites du logo).
    pub(super) fn logo(&self, pm: &mut Pixmap, x: f32, y: f32, width: f32, lift: (f32, f32), alpha: f32) {
        let (small, base, piece_t, stroke) = Self::logo_xf(x, y, width, lift);
        let p = &self.paths;
        let (bs, ps, pc) = if small {
            (&p.body_slab_small, &p.piece_slab_small, &p.piece_small)
        } else {
            (&p.body_slab, &p.piece_slab, &p.piece)
        };
        Self::draw_shape(pm, bs, ACCENT_EDGE, alpha, base, &stroke);
        Self::draw_shape(pm, ps, ACCENT_EDGE, alpha, piece_t, &stroke);
        Self::draw_shape(pm, &p.body, ACCENT, alpha, base, &stroke);
        Self::draw_shape(pm, pc, ACCENT_HOVER, alpha, piece_t, &stroke);
    }

    /// Partie fixe du logo (le corps), grande variante ; ne recouvre jamais le morceau.
    pub(super) fn logo_body(&self, pm: &mut Pixmap, g: &Geo) {
        let (_, base, _, stroke) = Self::logo_xf(g.logo_x, g.logo_y, g.logo_w, (0.0, 0.0));
        Self::draw_shape(pm, &self.paths.body_slab, ACCENT_EDGE, g.a, base, &stroke);
        Self::draw_shape(pm, &self.paths.body, ACCENT, g.a, base, &stroke);
    }

    /// Partie animee du logo (le morceau flotte).
    pub(super) fn logo_piece(&self, pm: &mut Pixmap, g: &Geo, lift: (f32, f32)) {
        let (_, _, piece_t, stroke) = Self::logo_xf(g.logo_x, g.logo_y, g.logo_w, lift);
        Self::draw_shape(pm, &self.paths.piece_slab, ACCENT_EDGE, g.a, piece_t, &stroke);
        Self::draw_shape(pm, &self.paths.piece, ACCENT_HOVER, g.a, piece_t, &stroke);
    }
}
