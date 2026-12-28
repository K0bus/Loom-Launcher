//! Cache disque des jaquettes / bannières (Slint ne charge pas d'URL).
use std::path::PathBuf;

static VER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Compteur incrémenté à chaque image ajoutée au cache (permet de savoir quand reconstruire un modèle d'UI).
pub fn version() -> u64 { VER.load(std::sync::atomic::Ordering::Relaxed) }

fn cache_dir() -> PathBuf {
    let d = dirs::cache_dir().unwrap_or_else(|| PathBuf::from(".")).join("loom/native-images");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn stem_for(url: &str) -> String {
    use sha1::{Digest, Sha1};
    let h = Sha1::digest(url.as_bytes());
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Chemin local si déjà en cache.
pub fn cached(url: &str) -> Option<PathBuf> {
    let stem = stem_for(url);
    ["jpg", "png"]
        .iter()
        .map(|e| cache_dir().join(format!("{stem}.{e}")))
        .find(|p| p.metadata().map(|m| m.len() > 0).unwrap_or(false))
}

pub async fn fetch(client: &reqwest::Client, url: &str) -> Option<PathBuf> {
    if let Some(p) = cached(url) { return Some(p); }
    let resp = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let bytes = resp.bytes().await.ok()?;
    // Valide que c'est une image décodable par Slint (évite d'écrire du HTML d'erreur)
    let ext = image_ext(&bytes)?;
    let stem = stem_for(url);
    if ext == "webp" {
        // Slint ne décode pas le WebP : conversion en PNG (transparence) ou JPEG
        let (out, e) = tokio::task::spawn_blocking(move || webp_to_raster(&bytes)).await.ok()??;
        let p = cache_dir().join(format!("{stem}.{e}"));
        std::fs::write(&p, out).ok()?;
        let _ = std::fs::remove_file(cache_dir().join(format!("{stem}.webp")));
        VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Some(p);
    }
    let p = cache_dir().join(format!("{stem}.{ext}"));
    std::fs::write(&p, &bytes).ok()?;
    VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(p)
}

fn webp_to_raster(bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    if img.color().has_alpha() {
        img.write_to(&mut out, image::ImageFormat::Png).ok()?;
        Some((out.into_inner(), "png"))
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&img.to_rgb8()).ok()?;
        Some((out.into_inner(), "jpg"))
    }
}

fn image_ext(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8]) { Some("jpg") }
    else if b.starts_with(&[0x89, b'P', b'N', b'G']) { Some("png") }
    else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" { Some("webp") }
    else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webp_is_converted_for_slint() {
        // WebP 1x1 minimal (lossless)
        let webp: [u8; 34] = [0x52,0x49,0x46,0x46,0x1a,0,0,0,0x57,0x45,0x42,0x50,0x56,0x50,0x38,0x4c,0x0d,0,0,0,0x2f,0,0,0,0x10,0x07,0x10,0x11,0x11,0x88,0x88,0xfe,0x07,0];
        let (out, ext) = webp_to_raster(&webp).expect("décodage webp");
        assert!(ext == "png" || ext == "jpg");
        assert!(out.len() > 8);
    }

    #[test]
    fn image_formats_are_recognised_by_content() {
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF]), Some("jpg"));
        assert_eq!(image_ext(&[0x89, b'P', b'N', b'G', 0, 0]), Some("png"));
        assert_eq!(image_ext(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_ext(b"<html>erreur</html>"), None, "une page d'erreur n'est pas mise en cache");
    }

    #[test]
    fn cache_keys_are_stable_and_distinct() {
        assert_eq!(stem_for("https://a/b.jpg"), stem_for("https://a/b.jpg"));
        assert_ne!(stem_for("https://a/b.jpg"), stem_for("https://a/c.jpg"));
    }
}
