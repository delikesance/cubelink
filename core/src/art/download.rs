//! Téléchargement et contrôle des images : type réel, adresse permise, écriture atomique.

use super::*;

/// Type d'image reconnu par ses octets magiques : (MIME, extension).
pub fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else {
        None
    }
}

pub(super) fn check_image_url(url: &str, allow_loopback: bool) -> Result<()> {
    let u = url::Url::parse(url).map_err(|_| invalid("URL d'image invalide"))?;
    if u.username() != "" || u.password().is_some() {
        return Err(invalid("URL d'image refusée"));
    }
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if allow_loopback
        && matches!(u.scheme(), "http" | "https")
        && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
    {
        return Ok(());
    }
    if u.scheme() != "https" || !ART_HOSTS.contains(&host.as_str()) {
        return Err(invalid(format!("hôte d'image non autorisé ({host})")));
    }
    Ok(())
}

pub(super) fn client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    // Pas de délai global par image : une capture lente mais vivante ne doit pas être coupée à 20 s. Le temps total
    // est borné par l'échéance de `fetch_art` ; le délai de lecture coupe un flux muet.
    C.get_or_init(|| {
        http::client_with(http::Timeouts::DOWNLOAD, Some(concat!("cubelink/", env!("CARGO_PKG_VERSION"))), false)
    })
}

/// Écriture atomique : fichier temporaire puis renommage. Le temporaire est unique : deux écritures simultanées du
/// même fichier (miniature demandée par deux composants à la fois) ne se marchent pas dessus.
pub(super) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let tmp = dir.join(format!("{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let res = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, dir.join(name)));
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Télécharge une image (flux plafonné, octets magiques vérifiés) dans `dir` sous `<stem>.<ext>`.
pub(super) async fn download_image(url: &str, allow_loopback: bool, dir: &Path, stem: &str) -> Result<String> {
    check_image_url(url, allow_loopback)?;
    let resp = client().get(url).send().await.map_err(|e| Error::Network(e.without_url().to_string()))?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!("HTTP {} pour une image", resp.status().as_u16())));
    }
    if resp.content_length().is_some_and(|l| l > MAX_IMAGE_BYTES) {
        return Err(invalid("image trop grosse"));
    }
    let mut buf: Vec<u8> = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| Error::Network(e.without_url().to_string()))?;
        if buf.len() as u64 + chunk.len() as u64 > MAX_IMAGE_BYTES {
            return Err(invalid("image trop grosse"));
        }
        buf.extend_from_slice(&chunk);
    }
    let (_, ext) = sniff(&buf).ok_or_else(|| invalid("format d'image non reconnu"))?;
    let name = format!("{stem}.{ext}");
    write_atomic(dir, &name, &buf)?;
    Ok(name)
}
