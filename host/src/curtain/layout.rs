//! Mise en page et couche statique.

use super::assets::{ACCENT, BG, LINE, MUTED, SURFACE2, TEXT};
use super::draw::{col, fill_rr, stroke_rr};
use super::frame::Model;
use super::{Curtain, Geo, Rect4};
use tiny_skia::{GradientStop, Paint, Pixmap, Point, RadialGradient, SpreadMode, Transform};

impl Curtain {
    /// Fond des panneaux : `--bg` avec une lueur d'accent tres douce derriere le logo.
    fn background(&mut self, w: u32, h: u32) -> &Pixmap {
        let key = (w, h);
        if self.bg.is_none() || self.bg_key != key {
            let mut pm = Pixmap::new(w, h).expect("pixmap");
            pm.fill(col(BG, 1.0));
            let full = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap();
            let c = Point::from_xy(w as f32 / 2.0, h as f32 * 0.40);
            if let Some(sh) = RadialGradient::new(
                c,
                0.0,
                c,
                (w.max(h) as f32) * 0.55,
                vec![GradientStop::new(0.0, col(ACCENT, 0.10)), GradientStop::new(1.0, col(ACCENT, 0.0))],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let p = Paint { shader: sh, ..Paint::default() };
                pm.fill_rect(full, &p, Transform::identity(), None);
            }
            self.bg = Some(pm);
            self.bg_key = key;
        }
        self.bg.as_ref().unwrap()
    }

    /// Mise en page (pixels) pour une taille / echelle / opacite de carte.
    pub(super) fn geo(w: u32, h: u32, scale: f32, card: f32) -> Geo {
        let (logo_w, gap1, cap_h, gap2, title_h, gap3, bar_h, gap4, line_h, gap5, note_h) =
            (84.0, 26.0, 14.0, 8.0, 32.0, 30.0, 14.0, 16.0, 22.0, 6.0, 18.0);
        let logo_h = logo_w * 248.0 / 232.0;
        let content = logo_h + gap1 + cap_h + gap2 + title_h + gap3 + bar_h + gap4 + line_h + gap5 + note_h;
        let fit = ((h as f32 - 48.0) / (content * scale)).clamp(0.6, 1.0);
        let s = scale * fit;
        let a = card.clamp(0.0, 1.0);
        let e = a; // le contenu monte legerement en apparaissant
        let bw = (520.0 * s).min(w as f32 * 0.78).max(220.0);
        let x0 = (w as f32 - bw) / 2.0;
        let y = (h as f32 - content * s) / 2.0 - h as f32 * 0.02 + (1.0 - e) * 10.0 * s;
        let logo_x = (w as f32 - logo_w * s) / 2.0;
        let bar_y = y + (logo_h + gap1 + cap_h + gap2 + title_h + gap3) * s;
        let line_y = bar_y + (bar_h + gap4) * s;
        let bh = bar_h * s;
        let (wi, hi) = (w as i64, h as i64);
        let clamp = |x0: f32, y0: f32, x1: f32, y1: f32| Rect4 {
            x0: (x0.floor() as i64).clamp(0, wi) as usize,
            y0: (y0.floor() as i64).clamp(0, hi) as usize,
            x1: (x1.ceil() as i64).clamp(0, wi) as usize,
            y1: (y1.ceil() as i64).clamp(0, hi) as usize,
        };
        // le morceau du logo : unites 155..250 x 0..140, transformees comme dans `logo_xf` (marge large pour le flottement et le trait)
        let k = logo_w * s / 232.0;
        let (ox, oy) = (logo_x - 16.0 * k + 6.0 * k, y - 10.0 * k - 12.0 * k);
        let piece_rect = clamp(ox + 155.0 * k - 2.0, oy - 2.0, ox + 250.0 * k + 2.0, oy + 140.0 * k + 2.0);
        let bar_rect = clamp(x0 - 3.0, bar_y - 3.0, x0 + bw + 3.0, bar_y + bh + 3.0 * s + 3.0);
        let pct_rect = clamp(x0 + bw - 70.0 * s, line_y - 2.0, x0 + bw + 4.0, line_y + line_h * s + 2.0);
        Geo { s, a, x0, bw, bh, bar_y, line_y, logo_x, logo_y: y, logo_w: logo_w * s, piece_rect, bar_rect, pct_rect }
    }

    /// Reconstruit la couche statique : fond, corps du logo, legende, titre, piste de la barre, phrase, note.
    pub(super) fn build_base(&mut self, m: &Model, w: u32, h: u32, g: &Geo) {
        let mut base = match self.base.take() {
            Some(b) if b.width() == w && b.height() == h => b,
            _ => Pixmap::new(w, h).expect("pixmap"),
        };
        base.data_mut().copy_from_slice(self.background(w, h).data());
        let (s, a) = (g.s, g.a);
        if a > 0.0 {
            self.logo_body(&mut base, g);
            let mut y = g.logo_y + (84.0 * 248.0 / 232.0 + 26.0) * s;
            let cap = m.caption.to_uppercase();
            let cw = self.measure(2, 11.0 * s, 1.0 * s, &cap);
            self.text(&mut base, 2, 11.0 * s, 1.0 * s, (w as f32 - cw) / 2.0, y, MUTED, a, &cap);
            y += (14.0 + 8.0) * s;
            let title = self.fit(2, 26.0 * s, 0.2 * s, m.title, g.bw);
            let tw = self.measure(2, 26.0 * s, 0.2 * s, &title);
            self.text(&mut base, 2, 26.0 * s, 0.2 * s, (w as f32 - tw) / 2.0, y, TEXT, a, &title);
            // piste de la barre
            let (x0, bw, bh, by) = (g.x0, g.bw, g.bh, g.bar_y);
            fill_rr(&mut base, x0, by, bw, bh, bh / 2.0, col(SURFACE2, a));
            stroke_rr(&mut base, x0 + 0.5, by + 0.5, bw - 1.0, bh - 1.0, bh / 2.0, 1.0, col(LINE, a));
            // phrase a gauche
            let sentence = self.fit(1, 15.0 * s, 0.0, m.sentence, bw - 70.0 * s);
            self.text(&mut base, 1, 15.0 * s, 0.0, x0, g.line_y, TEXT, a, &sentence);
            // ligne rassurante (emplacement reserve : rien ne saute quand elle apparait)
            if let Some(n) = m.note {
                let n = self.fit(0, 13.0 * s, 0.0, n, bw);
                self.text(&mut base, 0, 13.0 * s, 0.0, x0, g.line_y + (22.0 + 6.0) * s, MUTED, a, &n);
            }
        }
        self.base = Some(base);
    }
}
