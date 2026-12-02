use super::*;

#[test]
fn decorations_rendues_quand_le_jeu_les_reecrit() {
    // GLFW (Minecraft 1.21) : drapeau « decorations » + decorations = toutes
    assert!(motif_needs_reset(Some(&[2, 0, 1, 0, 0])));
    // proprietes retirees : le gestionnaire de fenetres decore par defaut
    assert!(motif_needs_reset(None));
    // trop courtes : mal formees
    assert!(motif_needs_reset(Some(&[2])));
}

#[test]
fn decorations_deja_retirees_rien_a_faire() {
    assert!(!motif_needs_reset(Some(&MOTIF_UNDECORATED)));
}
