//! Conversion et composition de l'image finale (BGRA, panneaux).

use super::assets::ACCENT;
use super::Rect4;
use tiny_skia::Pixmap;

/// Recopie le rectangle `r` de `src` dans `dst` (memes dimensions, `w` pixels de large).
pub(super) fn restore(dst: &mut Pixmap, src: &Pixmap, w: usize, r: Rect4) {
    if r.x0 >= r.x1 {
        return;
    }
    let (d, s) = (dst.data_mut(), src.data());
    for y in r.y0..r.y1 {
        let (a, b) = ((y * w + r.x0) * 4, (y * w + r.x1) * 4);
        d[a..b].copy_from_slice(&s[a..b]);
    }
}

/// Transforme la scene opaque `scene` en deux panneaux qui se rejoignent au centre, ecrits dans `out` : `cover` 0..1.
/// Hors des panneaux : transparent (le jeu est visible dessous) ; une ombre douce et un liseré d'accent marquent le bord
/// des panneaux. Pixels premultiplies.
pub(super) fn apply_cover_into(scene: &Pixmap, out: &mut Pixmap, cover: f32, scale: f32) {
    let c = cover.clamp(0.0, 1.0);
    let (w, h) = (scene.width() as usize, scene.height() as usize);
    let l = ((w as f32 / 2.0 * c).floor() as usize).min(w); // panneau gauche : colonnes [0, l)
    let r = w.saturating_sub(l); // panneau droit : colonnes [r, w)
    let strip = ((3.0 * scale) as usize).max(2);
    let shadow = (28.0 * scale) as usize;
    let strip_a = 1.0 - ((c - 0.9) / 0.1).clamp(0.0, 1.0); // le liseré s'efface quand les panneaux se touchent
    let sh_a = 0.38 * strip_a;
    let shadow_a: Vec<u8> =
        (0..shadow).map(|k| (sh_a * (1.0 - k as f32 / shadow as f32).powi(2) * 255.0) as u8).collect();
    let src = scene.data();
    let data = out.data_mut();
    for y in 0..h {
        let src_row = &src[y * w * 4..(y + 1) * w * 4];
        let row = &mut data[y * w * 4..(y + 1) * w * 4];
        if l < r {
            row[..l * 4].copy_from_slice(&src_row[..l * 4]);
            row[r * 4..].copy_from_slice(&src_row[r * 4..]);
            row[l * 4..r * 4].fill(0);
            for (k, &a) in shadow_a.iter().enumerate() {
                for x in [l + k, r - 1 - k] {
                    if x >= l && x < r {
                        row[x * 4 + 3] = a; // noir premultiplie
                    }
                }
            }
        } else {
            row.copy_from_slice(src_row);
        }
        for k in 0..strip.min(l) {
            for x in [l - 1 - k, r + k] {
                if x < w {
                    let i = x * 4;
                    for j in 0..3 {
                        let d = row[i + j] as f32;
                        row[i + j] = (d + (ACCENT[j] as f32 - d) * strip_a) as u8;
                    }
                }
            }
        }
    }
}

/// Pixels BGRA (ordre Windows) d'une image rendue.
pub fn to_bgra(pm: &Pixmap) -> Vec<u8> {
    let mut v = Vec::new();
    to_bgra_into(pm, &mut v);
    v
}

/// Comme `to_bgra`, dans un tampon reutilisable (redimensionne si besoin, sans allocation ensuite).
pub fn to_bgra_into(pm: &Pixmap, out: &mut Vec<u8>) {
    let src = pm.data();
    out.resize(src.len(), 0);
    bgra_into_slice(src, out);
}

/// Echange R et B de `src` (RGBA premultiplie) vers `dst` (meme longueur, multiple de 4) : par exemple directement dans
/// la memoire d'une DIB section.
pub fn bgra_into_slice(src: &[u8], dst: &mut [u8]) {
    assert_eq!(src.len(), dst.len());
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        let v = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let v = (v & 0xFF00_FF00) | ((v & 0xFF) << 16) | ((v >> 16) & 0xFF);
        *d = v.to_le_bytes();
    }
}
