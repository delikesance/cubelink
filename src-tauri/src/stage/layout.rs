//! Géométrie de la zone de jeu : marges publiées par l'interface et rectangle correspondant.

/// Geometrie de secours (pixels CSS), utilisee seulement tant que l'interface n'a pas publie la sienne (`stage_layout`) :
/// la source de verite est le DOM (`--titlebar-h`, `--panel-w`).
pub(super) const FALLBACK_TITLEBAR_CSS_PX: f64 = 36.0;
pub(super) const FALLBACK_PANEL_CSS_PX: f64 = 380.0;

/// Zone de jeu publiee par l'interface, retenue en MARGES par rapport a la zone cliente (pixels physiques) : un redimensionnement
/// s'applique ainsi tout de suite, sans attendre la publication suivante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub panel_w: i32,
}

impl Layout {
    /// Pur : marges deduites d'un rectangle `(x, y, w, h)` dans une zone cliente `(cw, ch)`.
    pub fn from_rect(x: i32, y: i32, w: i32, h: i32, panel_w: i32, cw: i32, ch: i32) -> Layout {
        // L'interface arrondit x, y, w, h separement : a une echelle fractionnaire (125 %, 150 %) le bord oppose peut tomber a
        // 1 px du bord de la fenetre. Une marge de 1 px est donc un artefact d'arrondi, pas une marge voulue.
        let snap = |m: i32| if m <= 1 { 0 } else { m };
        Layout {
            left: x.max(0),
            top: y.max(0),
            right: snap(cw - x - w),
            bottom: snap(ch - y - h),
            panel_w: panel_w.max(0),
        }
    }

    /// Pur : rectangle `(x, y, w, h)` de la zone de jeu pour une zone cliente `(cw, ch)`.
    pub fn rect(&self, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
        (self.left, self.top, (cw - self.left - self.right).max(1), (ch - self.top - self.bottom).max(1))
    }
}
