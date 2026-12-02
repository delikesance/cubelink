//! Palette du launcher, polices et chemins SVG du logo.

// ---- tokens.css
pub(super) const BG: [u8; 3] = [0x13, 0x11, 0x16];

pub(super) const SURFACE2: [u8; 3] = [0x24, 0x20, 0x29];

pub(super) const LINE: [u8; 3] = [0x33, 0x2E, 0x3A];

pub(super) const TEXT: [u8; 3] = [0xF4, 0xF1, 0xEC];

pub(super) const MUTED: [u8; 3] = [0xB0, 0xA8, 0xB4];

pub(super) const ACCENT: [u8; 3] = [0x4F, 0xC3, 0xE8];

pub(super) const ACCENT_HOVER: [u8; 3] = [0x6F, 0xD3, 0xF0];

pub(super) const ACCENT_EDGE: [u8; 3] = [0x1E, 0x7F, 0xA3];

pub(super) static INTER: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");

pub(super) static INTER_SEMI: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");

pub(super) static GROTESK: &[u8] = include_bytes!("../../assets/fonts/SpaceGrotesk-Bold.ttf");

// Logo p4-bloc (src/screens/Login/Logo.tsx, variante normale), repere 256.
pub(super) const BODY: &str = "M24 104Q24 84 44 84L104 84Q118 84 118 98L118 118Q118 140 140 140L160 140Q174 140 174 154L174 214Q174 234 154 234L44 234Q24 234 24 214Z";

pub(super) const PIECE: &str = "M172 56Q172 36 192 36L208 36Q228 36 228 56L228 72Q228 92 208 92L192 92Q172 92 172 72Z";

pub(super) const BODY_SLAB: &str = "M24 124Q24 104 44 104L104 104Q118 104 118 118L118 138Q118 160 140 160L160 160Q174 160 174 174L174 234Q174 254 154 254L44 254Q24 254 24 234Z";

pub(super) const PIECE_SLAB: &str =
    "M172 76Q172 56 192 56L208 56Q228 56 228 76L228 92Q228 112 208 112L192 112Q172 112 172 92Z";

pub(super) const BODY_SLAB_SMALL: &str = "M24 128Q24 108 44 108L104 108Q118 108 118 122L118 142Q118 164 140 164L160 164Q174 164 174 178L174 238Q174 258 154 258L44 258Q24 258 24 238Z";

pub(super) const PIECE_SMALL: &str =
    "M168 48Q168 28 188 28L212 28Q232 28 232 48L232 72Q232 92 212 92L188 92Q168 92 168 72Z";

pub(super) const PIECE_SLAB_SMALL: &str =
    "M168 72Q168 52 188 52L212 52Q232 52 232 72L232 96Q232 116 212 116L188 116Q168 116 168 96Z";
