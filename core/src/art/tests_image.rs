//! Tests des images locales et des vignettes.

use super::local_image::{image_data_url, image_data_url_sized, set_custom_image};
use super::tests::{store, JPG, PNG};
use super::*;

#[test]
fn data_url_refuses_foreign_files() {
    let (_t, s, i) = store();
    let dir = s.art_dir(&i.id).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.png"), PNG).unwrap();
    std::fs::write(dir.join("icon.png"), PNG).unwrap();
    // Pas d'art : refusé.
    assert!(image_data_url(&s, &i.id, "icon.png").is_err());
    let art = InstanceArt {
        source: "custom".into(),
        project_id: String::new(),
        title: "t".into(),
        author: String::new(),
        summary: String::new(),
        color: None,
        icon: Some("icon.png".into()),
        screenshots: vec![],
        page_url: None,
    };
    s.set_art(&i.id, Some(art)).unwrap();
    assert!(image_data_url(&s, &i.id, "icon.png").is_ok());
    for bad in ["secret.png", "../instance.json", "..", "a/b.png", "a\\b.png", "", "..\\x", "C:\\x.png", "/etc/passwd"]
    {
        assert!(image_data_url(&s, &i.id, bad).is_err(), "{bad:?}");
    }
    assert!(image_data_url(&s, "../x", "icon.png").is_err());
    // Contenu qui n'est pas une image : refusé.
    std::fs::write(dir.join("icon.png"), b"<svg/>").unwrap();
    assert!(image_data_url(&s, &i.id, "icon.png").is_err());
}

#[test]
fn set_custom_image_rules_and_replacement() {
    let (t, s, i) = store();
    let f = |n: &str, b: &[u8]| {
        let p = t.path().join(n);
        std::fs::write(&p, b).unwrap();
        p.display().to_string()
    };
    let png = f("a.png", PNG);
    // Rôle, chemin relatif, extension, magic, taille.
    assert!(set_custom_image(&s, &i.id, &png, "logo").is_err());
    assert!(set_custom_image(&s, &i.id, "a.png", "icon").is_err());
    assert!(set_custom_image(&s, &i.id, &f("a.gif", b"GIF89a.."), "icon").is_err());
    assert!(set_custom_image(&s, &i.id, &f("b.png", b"pas une image"), "icon").is_err());
    assert!(
        set_custom_image(&s, &i.id, &f("c.jpg", PNG), "icon").is_ok(),
        "le type vient des octets, pas de l'extension"
    );
    let big = vec![0xFFu8, 0xD8, 0xFF]
        .into_iter()
        .chain(std::iter::repeat_n(0u8, MAX_LOCAL_IMAGE_BYTES as usize))
        .collect::<Vec<_>>();
    assert!(set_custom_image(&s, &i.id, &f("big.jpg", &big), "banner").is_err());
    assert!(set_custom_image(&s, &i.id, &t.path().join("absent.png").display().to_string(), "icon").is_err());
    assert!(set_custom_image(&s, "../x", &png, "icon").is_err());

    let a = s.get(&i.id).unwrap().art.unwrap();
    assert_eq!((a.source.as_str(), a.title.as_str(), a.icon.as_deref()), ("custom", "Mon Pack", Some("icon.png")));
    // Remplacement d'icône par un jpeg : l'ancien fichier disparaît.
    let jpg = f("d.jpeg", JPG);
    let u = set_custom_image(&s, &i.id, &jpg, "icon").unwrap();
    assert_eq!(u.art.as_ref().unwrap().icon.as_deref(), Some("icon.jpg"));
    let dir = s.art_dir(&i.id).unwrap();
    assert!(!dir.join("icon.png").exists() && dir.join("icon.jpg").is_file());
    // Bannière : première capture, remplacée sans doublon.
    let u = set_custom_image(&s, &i.id, &png, "banner").unwrap();
    assert_eq!(u.art.as_ref().unwrap().screenshots, vec!["shot-1.png"]);
    let u = set_custom_image(&s, &i.id, &jpg, "banner").unwrap();
    assert_eq!(u.art.unwrap().screenshots, vec!["shot-1.jpg"]);
    assert!(!dir.join("shot-1.png").exists() && dir.join("shot-1.jpg").is_file());
}

// ---------- miniatures ----------

fn encode_img(w: u32, h: u32, alpha: bool, fmt: image::ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    if alpha {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, if x % 2 == 0 { 255 } else { 90 }])
        });
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, fmt).unwrap();
    } else {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 7]));
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, fmt).unwrap();
    }
    out.into_inner()
}

fn decode_data_url(u: &str) -> (String, image::DynamicImage, Vec<u8>) {
    let (head, b64) = u.strip_prefix("data:").unwrap().split_once(";base64,").unwrap();
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
    (head.to_string(), image::load_from_memory(&bytes).unwrap(), bytes)
}

fn custom(s: &InstanceStore, id: &str, dir: &Path, name: &str, bytes: &[u8], role: &str) {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    set_custom_image(s, id, &p.display().to_string(), role).unwrap();
}

/// Les commandes tournent en parallèle (`spawn_blocking`) : la même miniature demandée par plusieurs threads à la
/// fois doit réussir partout, ne laisser qu'un fichier et aucun `.tmp`.
#[test]
fn thumbnail_concurrent_requests_leave_one_file() {
    let (t, s, i) = store();
    custom(&s, &i.id, t.path(), "big.jpg", &encode_img(1600, 900, false, image::ImageFormat::Jpeg), "icon");
    let urls: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..8).map(|_| sc.spawn(|| image_data_url(&s, &i.id, "icon.jpg").unwrap())).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(urls.iter().all(|u| u.starts_with("data:image/jpeg;base64,")));
    let names: Vec<String> = std::fs::read_dir(s.art_dir(&i.id).unwrap().join(".thumbs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "une seule miniature, aucun .tmp : {names:?}");
    assert!(!names[0].ends_with(".tmp"));
}

#[test]
fn thumbnail_downscales_caches_and_invalidates() {
    let (t, s, i) = store();
    let big = encode_img(1600, 900, false, image::ImageFormat::Jpeg);
    custom(&s, &i.id, t.path(), "big.jpg", &big, "icon");
    let url = image_data_url(&s, &i.id, "icon.jpg").unwrap();
    let (mime, img, bytes) = decode_data_url(&url);
    assert_eq!(mime, "image/jpeg");
    assert_eq!((img.width(), img.height()), (512, 288), "ratio conservé, plus grand côté 512");
    assert!(bytes.len() < big.len(), "plus léger que l'original");
    // Cache sur disque, une seule miniature ; un second appel renvoie la même chose.
    let thumbs = s.art_dir(&i.id).unwrap().join(".thumbs");
    let count = || std::fs::read_dir(&thumbs).unwrap().flatten().count();
    assert_eq!(count(), 1);
    assert_eq!(image_data_url(&s, &i.id, "icon.jpg").unwrap(), url);
    // Le cache est réellement lu : on y met une autre image valide, elle est renvoyée telle quelle.
    let cached = std::fs::read_dir(&thumbs).unwrap().flatten().next().unwrap().path();
    let marker = encode_img(10, 10, false, image::ImageFormat::Jpeg);
    std::fs::write(&cached, &marker).unwrap();
    let (_, m, _) = decode_data_url(&image_data_url(&s, &i.id, "icon.jpg").unwrap());
    assert_eq!((m.width(), m.height()), (10, 10));
    // Cache corrompu : regénéré.
    std::fs::write(&cached, b"pourri").unwrap();
    let (_, r, _) = decode_data_url(&image_data_url(&s, &i.id, "icon.jpg").unwrap());
    assert_eq!(r.width(), 512);
    // La source change (même nom, autre contenu) : nouvelle miniature, l'ancienne est supprimée.
    let big2 = encode_img(900, 1800, false, image::ImageFormat::Jpeg);
    custom(&s, &i.id, t.path(), "big2.jpg", &big2, "icon");
    let (_, n, _) = decode_data_url(&image_data_url(&s, &i.id, "icon.jpg").unwrap());
    assert_eq!((n.width(), n.height()), (256, 512));
    assert_eq!(count(), 1, "miniature périmée supprimée");
    // Taille demandée : bornée et mise en cache à part.
    let (_, small, _) = decode_data_url(&image_data_url_sized(&s, &i.id, "icon.jpg", 128).unwrap());
    assert_eq!(small.height(), 128);
    assert_eq!(count(), 2);
    let (_, huge, _) = decode_data_url(&image_data_url_sized(&s, &i.id, "icon.jpg", 1).unwrap());
    assert_eq!(huge.height(), 64, "plancher à 64 px");
}

#[test]
fn thumbnail_keeps_alpha_and_passes_small_or_undecodable_images_through() {
    let (t, s, i) = store();
    // Transparence : PNG conservé.
    let rgba = encode_img(700, 700, true, image::ImageFormat::Png);
    custom(&s, &i.id, t.path(), "a.png", &rgba, "icon");
    let (mime, img, _) = decode_data_url(&image_data_url(&s, &i.id, "icon.png").unwrap());
    assert_eq!((mime.as_str(), img.width(), img.color().has_alpha()), ("image/png", 512, true));
    // Déjà petite : octets d'origine, aucun cache.
    let small = encode_img(100, 60, false, image::ImageFormat::Png);
    custom(&s, &i.id, t.path(), "s.png", &small, "banner");
    let u = image_data_url(&s, &i.id, "shot-1.png").unwrap();
    assert_eq!(decode_data_url(&u).2, small);
    // Faux PNG (octets magiques seuls) : original renvoyé, pas d'erreur.
    let dir = s.art_dir(&i.id).unwrap();
    std::fs::write(dir.join("shot-1.png"), PNG).unwrap();
    assert!(image_data_url(&s, &i.id, "shot-1.png").unwrap().starts_with("data:image/png;base64,"));
    // Les noms hors de l'instance restent refusés, même avec le cache.
    assert!(image_data_url(&s, &i.id, ".thumbs").is_err());
    assert!(image_data_url(&s, &i.id, "../icon.png").is_err());
}
