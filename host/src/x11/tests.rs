use super::{initial_scale, sanitize_scale};

#[test]
fn echelle_de_depart_depuis_gdk_scale() {
    assert_eq!(initial_scale(None), 1.0);
    assert_eq!(initial_scale(Some("2")), 2.0);
    assert_eq!(initial_scale(Some(" 1.5 ")), 1.5);
    assert_eq!(initial_scale(Some("0.5")), 1.0);
    assert_eq!(initial_scale(Some("abc")), 1.0);
    assert_eq!(initial_scale(Some("nan")), 1.0);
}

#[test]
fn echelle_aberrante_ramenee_dans_les_bornes() {
    assert_eq!(sanitize_scale(f32::NAN), 1.0);
    assert_eq!(sanitize_scale(f32::INFINITY), 1.0);
    assert_eq!(sanitize_scale(0.0), 1.0);
    assert_eq!(sanitize_scale(-2.0), 1.0);
    assert_eq!(sanitize_scale(1.5), 1.5);
    assert_eq!(sanitize_scale(2.0), 2.0);
    assert_eq!(sanitize_scale(9.0), 4.0);
}
