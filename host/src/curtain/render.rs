//! Rendu de l'image : barre, titre, image complète.

use super::assets::{ACCENT, ACCENT_EDGE, BG, LINE, MUTED, SURFACE2, TEXT};
use super::draw::{col, fill_rr, paint, rrect};
use super::frame::Model;
use super::output::{apply_cover_into, restore};
use super::{BaseKey, Curtain, Geo};
use ab_glyph::{Font, PxScale, ScaleFont};
use tiny_skia::{Color, FillRule, Mask, Paint, PathBuilder, Pixmap, Stroke, Transform};

impl Curtain {
    /// Dessine une image complete `w` x `h` ; `scale` = facteur d'echelle ecran (DPI). Copie le resultat ; preferer `render_ref`.
    pub fn render(&mut self, m: &Model, w: u32, h: u32, scale: f32) -> Pixmap {
        self.render_ref(m, w, h, scale).clone()
    }

    /// Comme `render` sans allocation : la couche statique est mise en cache entre images (seuls la barre, le pourcentage
    /// et le morceau du logo sont redessines) et l'image retournee est reutilisee (valide jusqu'au prochain appel).
    pub fn render_ref(&mut self, m: &Model, w: u32, h: u32, scale: f32) -> &Pixmap {
        let (w, h) = (w.max(1), h.max(1));
        let g = Self::geo(w, h, scale, m.card);
        let key = BaseKey {
            w,
            h,
            scale: scale.to_bits(),
            card: g.a.to_bits(),
            title: m.title.to_string(),
            caption: m.caption.to_string(),
            sentence: m.sentence.to_string(),
            note: m.note.map(str::to_string),
        };
        let fresh = self.base_key.as_ref() != Some(&key) || self.base.is_none() || self.scene.is_none();
        if fresh {
            self.build_base(m, w, h, &g);
            self.base_key = Some(key);
            let base = self.base.as_ref().unwrap();
            match self.scene.as_mut() {
                Some(sc) if sc.width() == w && sc.height() == h => sc.data_mut().copy_from_slice(base.data()),
                _ => self.scene = Some(base.clone()),
            }
        }
        let mut scene = self.scene.take().unwrap();
        let base = self.base.take().unwrap();
        let bw = w as usize;
        let f = m.fraction.clamp(0.0, 1.0);
        if g.a > 0.0 {
            if !fresh {
                for r in [g.piece_rect, g.bar_rect, g.pct_rect] {
                    restore(&mut scene, &base, bw, r);
                }
            }
            // logo : le morceau flotte doucement (« le lien » qui se fait) ; au repos si mouvement reduit
            let bob = if m.calm { 0.0 } else { (m.t * 2.2).sin() };
            self.logo_piece(&mut scene, &g, (3.0 * bob, -4.0 * bob - 2.0));
            self.bar(&mut scene, m, &g, f);
            let pct = format!("{} %", (f * 100.0).floor() as u32);
            let pw = self.measure(2, 15.0 * g.s, 0.0, &pct);
            self.text(&mut scene, 2, 15.0 * g.s, 0.0, g.x0 + g.bw - pw, g.line_y, MUTED, g.a, &pct);
        }
        self.base = Some(base);
        self.scene = Some(scene);
        if m.cover.clamp(0.0, 1.0) >= 1.0 {
            return self.scene.as_ref().unwrap();
        }
        let scene = self.scene.as_ref().unwrap();
        let out = match self.out.as_mut() {
            Some(o) if o.width() == w && o.height() == h => o,
            _ => self.out.insert(Pixmap::new(w, h).expect("pixmap")),
        };
        apply_cover_into(scene, out, m.cover, scale);
        self.out.as_ref().unwrap()
    }

    /// Remplissage de la barre (+ tranche 3D) et reflet qui glisse.
    fn bar(&mut self, pm: &mut Pixmap, m: &Model, g: &Geo, f: f32) {
        let (x0, bw, bh, y, s, a) = (g.x0, g.bw, g.bh, g.bar_y, g.s, g.a);
        let (w, h) = (pm.width(), pm.height());
        let fw = (bw * f).max(bh);
        fill_rr(pm, x0, y + 3.0 * s, fw, bh - 1.0 * s, bh / 2.0, col(ACCENT_EDGE, a));
        fill_rr(pm, x0, y, fw, bh - 1.0 * s, bh / 2.0, col(ACCENT, a));
        if m.calm {
            return;
        }
        let Some(clip) = rrect(x0, y, fw, bh, bh / 2.0) else { return };
        // masque persistant : seule la zone de la barre est remise a zero puis remplie (equivalent a un masque neuf)
        let mut mask = match self.mask.take() {
            Some(k) if k.width() == w && k.height() == h => k,
            _ => match Mask::new(w, h) {
                Some(k) => k,
                None => return,
            },
        };
        let r = g.bar_rect;
        let wu = w as usize;
        for row in r.y0..r.y1 {
            mask.data_mut()[row * wu + r.x0..row * wu + r.x1].fill(0);
        }
        mask.fill_path(&clip, FillRule::Winding, true, Transform::identity());
        let sweep = ((m.t * 0.55) % 1.0) * (fw + 120.0 * s) - 60.0 * s;
        let mut pt = Paint::default();
        pt.set_color(Color::from_rgba8(255, 255, 255, (46.0 * a) as u8));
        pt.anti_alias = true;
        let mut pb = PathBuilder::new();
        let (sx, sw) = (x0 + sweep, 36.0 * s);
        pb.move_to(sx + 10.0 * s, y);
        pb.line_to(sx + sw + 10.0 * s, y);
        pb.line_to(sx + sw - 10.0 * s, y + bh);
        pb.line_to(sx - 10.0 * s, y + bh);
        pb.close();
        if let Some(path) = pb.finish() {
            pm.fill_path(&path, &pt, FillRule::Winding, Transform::identity(), Some(&mask));
        }
        self.mask = Some(mask);
    }

    /// Barre de titre de la fenetre hote (36 px comme `.titlebar` du launcher) : logo a gauche, titre centre, trois boutons.
    /// `hover` : 0 reduire, 1 agrandir, 2 fermer.
    pub fn render_titlebar(
        &mut self,
        title: &str,
        w: u32,
        h: u32,
        scale: f32,
        hover: Option<u8>,
        maximized: bool,
    ) -> Pixmap {
        let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("pixmap");
        pm.fill(col(BG, 1.0));
        let (wf, hf) = (w as f32, h as f32);
        let s = scale;
        let bw = 46.0 * s;
        for i in 0..3u8 {
            let x = wf - bw * (3 - i) as f32;
            if hover == Some(i) {
                let c = if i == 2 { [0xF0, 0x70, 0x6E] } else { SURFACE2 };
                fill_rr(&mut pm, x, 0.0, bw, hf - 1.0, 0.0, col(c, 1.0));
            }
            let ink = if hover == Some(2) && i == 2 { [0x2A, 0x08, 0x08] } else { TEXT };
            let (cx, cy) = (x + bw / 2.0, (hf - 1.0) / 2.0);
            let mut pb = PathBuilder::new();
            let u = 5.0 * s;
            match i {
                0 => {
                    pb.move_to(cx - u, cy + 0.5);
                    pb.line_to(cx + u, cy + 0.5);
                }
                1 if !maximized => {
                    pb.move_to(cx - u + 0.5, cy - u + 0.5);
                    pb.line_to(cx + u - 0.5, cy - u + 0.5);
                    pb.line_to(cx + u - 0.5, cy + u - 0.5);
                    pb.line_to(cx - u + 0.5, cy + u - 0.5);
                    pb.close();
                }
                1 => {
                    let d = 2.0 * s;
                    pb.move_to(cx - u + 0.5, cy - u + d + 0.5);
                    pb.line_to(cx + u - d - 0.5, cy - u + d + 0.5);
                    pb.line_to(cx + u - d - 0.5, cy + u - 0.5);
                    pb.line_to(cx - u + 0.5, cy + u - 0.5);
                    pb.close();
                    pb.move_to(cx - u + d + 0.5, cy - u + d - 0.5);
                    pb.line_to(cx - u + d + 0.5, cy - u + 0.5);
                    pb.line_to(cx + u - 0.5, cy - u + 0.5);
                    pb.line_to(cx + u - 0.5, cy + u - d - 0.5);
                    pb.line_to(cx + u - d - 0.5, cy + u - d - 0.5);
                }
                _ => {
                    pb.move_to(cx - u, cy - u);
                    pb.line_to(cx + u, cy + u);
                    pb.move_to(cx + u, cy - u);
                    pb.line_to(cx - u, cy + u);
                }
            }
            if let Some(p) = pb.finish() {
                let st = Stroke { width: s.max(1.0), ..Stroke::default() };
                pm.stroke_path(&p, &paint(col(ink, 1.0)), &st, Transform::identity(), None);
            }
        }
        // logo (variante small) a gauche
        let lw = 18.0 * s;
        let lh = lw * 248.0 / 232.0;
        self.logo(&mut pm, 12.0 * s, (hf - 1.0 - lh) / 2.0, lw, (0.0, 0.0), 1.0);
        // titre centre (Space Grotesk 12 px, interlettrage .04em, --muted)
        let text = self.fit(2, 12.0 * s, 0.5 * s, title, wf - 2.0 * (bw * 3.0 + 8.0 * s));
        let tw = self.measure(2, 12.0 * s, 0.5 * s, &text);
        let lh2 = self.font(2).as_scaled(PxScale::from(12.0 * s)).height();
        self.text(&mut pm, 2, 12.0 * s, 0.5 * s, (wf - tw) / 2.0, (hf - 1.0 - lh2) / 2.0, MUTED, 1.0, &text);
        // filet bas
        let mut p = Paint::default();
        p.set_color(col(LINE, 1.0));
        pm.fill_rect(tiny_skia::Rect::from_xywh(0.0, hf - 1.0, wf, 1.0).unwrap(), &p, Transform::identity(), None);
        pm
    }
}
