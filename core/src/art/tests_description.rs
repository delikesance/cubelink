//! Tests de la description.

use super::description::{markdown_to_html, sanitize_description};

#[test]
fn nettoyage_garde_le_centrage_et_rien_d_autre_dans_style() {
    let h = sanitize_description(
        r#"<p style="text-align: center; background: url(https://e.vil/x)">a</p><div align="center">b</div>"#,
    );
    assert!(h.contains("text-align"), "{h}");
    assert!(!h.contains("background") && !h.contains("e.vil"), "{h}");
    assert!(h.contains(r#"align="center""#), "{h}");
}

#[test]
fn nettoyage_retire_les_blocs_vides() {
    let h = sanitize_description(
        r#"<p>a</p><p>&nbsp;</p><h2><span style="color:red">&nbsp;</span></h2><p><br></p><p>b</p>"#,
    );
    assert_eq!(h, "<p>a</p><p>b</p>");
}

#[test]
fn nettoyage_retire_le_dangereux_et_garde_la_mise_en_forme() {
    let h = sanitize_description(
        r#"<h2>Titre</h2><p onclick="x()">Texte <b>gras</b></p><script>alert(1)</script><iframe src="https://e.vil"></iframe><a href="javascript:alert(1)">j</a><a href="https://modrinth.com">ok</a><img src="https://cdn.modrinth.com/a.png" onerror="x()">"#,
    );
    assert!(h.contains("<h2>Titre</h2>") && h.contains("<b>gras</b>"));
    assert!(
        !h.contains("script")
            && !h.contains("iframe")
            && !h.contains("onclick")
            && !h.contains("onerror")
            && !h.contains("javascript")
    );
    assert!(h.contains(r#"href="https://modrinth.com""#) && h.contains(r#"target="_blank""#));
    assert!(h.contains(r#"src="https://cdn.modrinth.com/a.png""#));
}

#[test]
fn markdown_devient_html() {
    let h =
        sanitize_description(&markdown_to_html("# Pack\n\n**Fort** et [lien](https://x.org)\n\n<center>ok</center>"));
    assert!(h.contains("<h1>Pack</h1>") && h.contains("<strong>Fort</strong>") && h.contains("https://x.org"));
}
