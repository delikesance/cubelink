//! Primitives de dessin (couleurs, rectangles arrondis, chemins SVG).

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub(super) fn col(c: [u8; 3], a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub(super) fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(c);
    p.anti_alias = true;
    p
}

pub(super) fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.5522847 * r;
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
    b.finish()
}

pub(super) fn fill_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    if let Some(p) = rrect(x, y, w, h, r) {
        pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)] // primitive de dessin : rectangle + rayon + trait + couleur
pub(super) fn stroke_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Color) {
    if let Some(p) = rrect(x, y, w, h, r) {
        let s = Stroke { width, ..Stroke::default() };
        pm.stroke_path(&p, &paint(c), &s, Transform::identity(), None);
    }
}

/// Chemin SVG minimal (M, L, Q, Z absolus) : suffit au logo.
pub(super) fn svg_path(d: &str) -> Option<tiny_skia::Path> {
    let mut toks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !cur.is_empty() {
                toks.push(std::mem::take(&mut cur));
            }
            toks.push(ch.to_string());
        } else if ch == ' ' || ch == ',' {
            if !cur.is_empty() {
                toks.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        toks.push(cur);
    }
    let num = |i: usize| toks.get(i).and_then(|t| t.parse::<f32>().ok());
    let mut b = PathBuilder::new();
    let mut i = 0;
    while i < toks.len() {
        match toks[i].as_str() {
            "M" => {
                b.move_to(num(i + 1)?, num(i + 2)?);
                i += 3;
            }
            "L" => {
                b.line_to(num(i + 1)?, num(i + 2)?);
                i += 3;
            }
            "Q" => {
                b.quad_to(num(i + 1)?, num(i + 2)?, num(i + 3)?, num(i + 4)?);
                i += 5;
            }
            "Z" => {
                b.close();
                i += 1;
            }
            _ => return None,
        }
    }
    b.finish()
}
