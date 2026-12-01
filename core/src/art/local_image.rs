//! Images locales : vignettes, URL de données et images choisies par l'utilisateur.

use super::download::{sniff, write_atomic};
use super::*;

pub(super) fn check_file_name(file: &str) -> Result<()> {
    if file.is_empty() || file.len() > 64 || file == "." || file.contains("..") || file.contains(['/', '\\', ':', '\0'])
    {
        return Err(invalid("nom de fichier d'illustration invalide"));
    }
    Ok(())
}

/// Côté maximal (px) des miniatures renvoyées à l'interface.
pub const THUMB_MAX_PX: u32 = 512;
/// Au-delà, l'image source n'est pas décodée (bombe de décompression) : on renvoie l'original.
pub(super) const MAX_DECODE_PIXELS: u64 = 40_000_000;
/// Sous-dossier de `art/` qui contient les miniatures en cache (supprimé avec `art/`).
pub(super) const THUMB_DIR: &str = ".thumbs";
pub(super) const THUMB_JPEG_QUALITY: u8 = 82;

pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Miniature de `bytes` dont le plus grand côté vaut au plus `max` px, ré-encodée : PNG si l'image a de la
/// transparence, sinon JPEG. `None` si le format n'est pas décodable (p. ex. GIF), si l'image est
/// démesurée, ou si elle tient déjà dans `max` (l'original est alors renvoyé tel quel par l'appelant).
pub fn make_thumbnail(bytes: &[u8], max: u32) -> Option<(&'static str, Vec<u8>)> {
    use image::{ImageEncoder, ImageReader};
    let max = max.max(1);
    let dims = || ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok();
    let (w, h) = dims()?;
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS || (w <= max && h <= max) {
        return None;
    }
    let img = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.decode().ok()?;
    let small = img.thumbnail(max, max);
    let mut out = Vec::new();
    if small.color().has_alpha() {
        let rgba = small.to_rgba8();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
            .ok()?;
        Some(("image/png", out))
    } else {
        let rgb = small.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, THUMB_JPEG_QUALITY)
            .write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
            .ok()?;
        Some(("image/jpeg", out))
    }
}

/// Empreinte d'invalidation d'un fichier source : taille + date de modification (ns).
pub(super) fn source_stamp(meta: &std::fs::Metadata) -> String {
    let ns =
        meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    format!("{}-{ns}", meta.len())
}

/// Data URL d'une miniature (<= `THUMB_MAX_PX`) d'un fichier d'art appartenant à l'instance.
/// Voir [`image_data_url_sized`].
pub fn image_data_url(store: &InstanceStore, instance_id: &str, file: &str) -> Result<String> {
    image_data_url_sized(store, instance_id, file, THUMB_MAX_PX)
}

/// Data URL (`data:image/...;base64,...`) d'une miniature de côté maximal `max_px` (borné à 64..=2048).
///
/// La miniature est mise en cache dans `art/.thumbs/` sous un nom qui porte la taille et l'empreinte du
/// fichier source (taille + date) : si la source change, l'ancienne miniature est ignorée puis supprimée.
/// Si l'image n'est pas redimensionnable (GIF, illisible, déjà petite), l'original est renvoyé tel quel.
pub fn image_data_url_sized(store: &InstanceStore, instance_id: &str, file: &str, max_px: u32) -> Result<String> {
    check_file_name(file)?;
    let max = max_px.clamp(64, 2048);
    let inst = store.get(instance_id)?;
    let art = inst.art.ok_or_else(|| Error::NotFound("cette instance n'a pas d'illustration".into()))?;
    let owned = art.icon.as_deref() == Some(file) || art.screenshots.iter().any(|s| s == file);
    if !owned {
        return Err(invalid("fichier d'illustration inconnu pour cette instance"));
    }
    let art_dir = store.art_dir(instance_id)?;
    let path = art_dir.join(file);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| Error::NotFound(format!("illustration {file}")))?;
    if !meta.is_file() || meta.len() > MAX_LOCAL_IMAGE_BYTES {
        return Err(invalid("illustration illisible"));
    }
    let thumbs = art_dir.join(THUMB_DIR);
    let prefix = format!("{file}.{max}.");
    let cached = format!("{prefix}{}", source_stamp(&meta));
    // Cache : lu seulement s'il est un fichier ordinaire, de taille raisonnable, d'un type image reconnu.
    for ext in ["jpg", "png"] {
        let p = thumbs.join(format!("{cached}.{ext}"));
        if let Ok(m) = std::fs::symlink_metadata(&p) {
            if m.is_file() && m.len() <= MAX_LOCAL_IMAGE_BYTES {
                if let Ok(b) = std::fs::read(&p) {
                    if let Some((mime, _)) = sniff(&b).filter(|(_, e)| *e == ext) {
                        return Ok(data_url(mime, &b));
                    }
                }
            }
        }
    }
    let bytes = std::fs::read(&path)?;
    let (mime, _) = sniff(&bytes).ok_or_else(|| invalid("format d'image non reconnu"))?;
    let Some((tmime, tbytes)) = make_thumbnail(&bytes, max) else {
        return Ok(data_url(mime, &bytes));
    };
    // Écriture au mieux : un échec (disque plein, lecture seule) ne doit jamais empêcher l'affichage.
    if std::fs::create_dir_all(&thumbs).is_ok() {
        let ext = if tmime == "image/png" { "png" } else { "jpg" };
        if write_atomic(&thumbs, &format!("{cached}.{ext}"), &tbytes).is_ok() {
            // Supprime les miniatures périmées de ce fichier (autre empreinte).
            if let Ok(rd) = std::fs::read_dir(&thumbs) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    // Un `.tmp` récent est l'écriture en cours d'un appel concurrent : on n'y touche pas ; un vieux est
                    // le reste d'un arrêt brutal.
                    let tmp_in_progress = n.ends_with(".tmp")
                        && !e
                            .metadata()
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age > STALE_STAGE);
                    if n.starts_with(&prefix)
                        && !tmp_in_progress
                        && n != format!("{cached}.jpg")
                        && n != format!("{cached}.png")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
    }
    Ok(data_url(tmime, &tbytes))
}

/// Copie une image locale dans `art/` comme icône (`role = "icon"`) ou bannière (`"banner"` : première capture).
/// Crée l'art « custom » s'il n'existe pas ; supprime l'ancien fichier remplacé.
pub fn set_custom_image(store: &InstanceStore, instance_id: &str, path: &str, role: &str) -> Result<Instance> {
    if role != "icon" && role != "banner" {
        return Err(invalid("rôle d'image inconnu (icon ou banner)"));
    }
    let src = Path::new(path);
    if !src.is_absolute() {
        return Err(invalid("chemin d'image invalide"));
    }
    let ext_ok = src
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg", "webp"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    if !ext_ok {
        return Err(invalid("l'image doit être au format png, jpg, jpeg ou webp"));
    }
    let inst = store.get(instance_id)?;
    let meta = std::fs::metadata(src).map_err(|_| Error::NotFound("image introuvable".into()))?;
    if !meta.is_file() {
        return Err(invalid("l'image doit être un fichier"));
    }
    if meta.len() > MAX_LOCAL_IMAGE_BYTES {
        return Err(invalid("image trop grosse (8 Mio maximum)"));
    }
    let bytes = std::fs::read(src)?;
    if bytes.len() as u64 > MAX_LOCAL_IMAGE_BYTES {
        return Err(invalid("image trop grosse (8 Mio maximum)"));
    }
    let ext = match sniff(&bytes) {
        Some((_, e)) if e != "gif" => e,
        _ => return Err(invalid("le contenu du fichier n'est pas une image png, jpeg ou webp")),
    };
    let dir = store.art_dir(instance_id)?;
    std::fs::create_dir_all(&dir)?;
    let stem = if role == "icon" { "icon" } else { "shot-1" };
    let name = format!("{stem}.{ext}");
    write_atomic(&dir, &name, &bytes)?;

    let mut art = inst.art.unwrap_or_else(|| InstanceArt {
        source: "custom".into(),
        project_id: String::new(),
        title: inst.name.clone(),
        author: String::new(),
        summary: String::new(),
        color: None,
        icon: None,
        screenshots: Vec::new(),
        page_url: None,
    });
    let old = if role == "icon" {
        art.icon.replace(name.clone())
    } else if art.screenshots.is_empty() {
        art.screenshots.push(name.clone());
        None
    } else {
        Some(std::mem::replace(&mut art.screenshots[0], name.clone()))
    };
    match store.set_art(instance_id, Some(art)) {
        Ok(updated) => {
            if let Some(o) = old.filter(|o| *o != name && check_file_name(o).is_ok()) {
                let _ = std::fs::remove_file(dir.join(o));
            }
            Ok(updated)
        }
        Err(e) => {
            let _ = std::fs::remove_file(dir.join(&name));
            Err(e)
        }
    }
}
