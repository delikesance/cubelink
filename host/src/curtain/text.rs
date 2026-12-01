//! Mesure et tracé du texte.

use super::Curtain;
use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
use tiny_skia::Pixmap;

impl Curtain {
    pub(super) fn font(&self, f: u8) -> &FontRef<'static> {
        match f {
            0 => &self.inter,
            1 => &self.semi,
            _ => &self.grotesk,
        }
    }

    pub(super) fn measure(&self, f: u8, size: f32, tracking: f32, s: &str) -> f32 {
        let sc = self.font(f).as_scaled(PxScale::from(size));
        let mut w = 0.0;
        let mut prev = None;
        for ch in s.chars() {
            let g = sc.glyph_id(ch);
            if let Some(p) = prev {
                w += sc.kern(p, g);
            }
            w += sc.h_advance(g) + tracking;
            prev = Some(g);
        }
        w
    }

    pub(super) fn fit(&self, f: u8, size: f32, tracking: f32, s: &str, max: f32) -> String {
        if self.measure(f, size, tracking, s) <= max {
            return s.to_string();
        }
        let mut out: String = s.to_string();
        while !out.is_empty() && self.measure(f, size, tracking, &format!("{out}…")) > max {
            out.pop();
        }
        format!("{out}…")
    }

    /// Dessine un texte (`y` = haut de la ligne).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn text(
        &self,
        pm: &mut Pixmap,
        f: u8,
        size: f32,
        tracking: f32,
        x: f32,
        y: f32,
        c: [u8; 3],
        alpha: f32,
        s: &str,
    ) {
        let font = self.font(f);
        let sc = font.as_scaled(PxScale::from(size));
        let base = y + sc.ascent();
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let data = pm.data_mut();
        let mut caret = x;
        let mut prev = None;
        for ch in s.chars() {
            let gid = sc.glyph_id(ch);
            if let Some(p) = prev {
                caret += sc.kern(p, gid);
            }
            let g = gid.with_scale_and_position(PxScale::from(size), point(caret, base));
            if let Some(og) = font.outline_glyph(g) {
                let b = og.px_bounds();
                let (bx, by) = (b.min.x as i32, b.min.y as i32);
                og.draw(|gx, gy, cov| {
                    let (px, py) = (bx + gx as i32, by + gy as i32);
                    if px < 0 || py < 0 || px >= w || py >= h {
                        return;
                    }
                    let a = (cov * alpha).clamp(0.0, 1.0);
                    let i = ((py * w + px) * 4) as usize;
                    for k in 0..3 {
                        let d = data[i + k] as f32;
                        data[i + k] = (d + (c[k] as f32 - d) * a) as u8;
                    }
                });
            }
            caret += sc.h_advance(gid) + tracking;
            prev = Some(gid);
        }
    }
}
