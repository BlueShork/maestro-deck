//! `ui.copyImage`: a plugin hands a base64 PNG, the host puts it on the
//! system clipboard. The sandboxed plugin frame cannot write the clipboard.

use std::io::Cursor;
use std::sync::Mutex;

use base64::Engine;

/// Base64 characters, matching the TS bridge limit.
pub const MAX_B64: usize = 10 * 1024 * 1024;
/// Widest / tallest image accepted. A small PNG can describe a huge canvas;
/// the header is checked before any pixel is decoded.
pub const MAX_SIDE: u32 = 8192;

/// One copy at a time: each holds a full RGBA buffer, and the plugin calling
/// this is untrusted.
static COPY: Mutex<()> = Mutex::new(());

pub fn decode_png(b64: &str) -> Result<(usize, usize, Vec<u8>), String> {
    if b64.len() > MAX_B64 {
        return Err("too_large: image is over 10 MB".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| format!("bad_request: invalid base64 ({e})"))?;
    let png = || image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png);
    let (w, h) = png()
        .into_dimensions()
        .map_err(|e| format!("bad_request: not a PNG ({e})"))?;
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("too_large: image is {w}x{h}, over {MAX_SIDE}px"));
    }
    let img = png()
        .decode()
        .map_err(|e| format!("bad_request: not a PNG ({e})"))?
        .to_rgba8();
    Ok((w as usize, h as usize, img.into_raw()))
}

pub fn copy_png(b64: &str) -> Result<(), String> {
    let _one = COPY.lock().unwrap_or_else(|e| e.into_inner());
    let (width, height, bytes) = decode_png(b64)?;
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("clipboard: {e}"))?;
    cb.set_image(arboard::ImageData {
        width,
        height,
        bytes: bytes.into(),
    })
    .map_err(|e| format!("clipboard: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png_b64() -> String {
        let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([250, 80, 15, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    }

    #[test]
    fn decodes_a_png_to_rgba() {
        let (w, h, bytes) = decode_png(&tiny_png_b64()).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&bytes[..4], &[250, 80, 15, 255]);
    }

    #[test]
    fn rejects_images_wider_than_the_cap_before_decoding() {
        let img = image::GrayImage::new(MAX_SIDE + 1, 1);
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(out.into_inner());
        assert!(decode_png(&b64).unwrap_err().starts_with("too_large"));
    }

    #[test]
    fn rejects_non_png_and_oversize() {
        assert!(decode_png("aGVsbG8=")
            .unwrap_err()
            .starts_with("bad_request"));
        assert!(decode_png("!!").unwrap_err().starts_with("bad_request"));
        assert!(decode_png(&"A".repeat(MAX_B64 + 1))
            .unwrap_err()
            .starts_with("too_large"));
    }

    fn noisy_png(w: u32, h: u32) -> Vec<u8> {
        // Deterministic noise so PNG compression can't hide decode errors.
        let mut x: u32 = 0x9e37_79b9;
        let img = image::RgbaImage::from_fn(w, h, |_, _| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            image::Rgba(x.to_le_bytes())
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn large_noisy_png_round_trips_pixel_exact() {
        let png = noisy_png(640, 480);
        let expected = image::load_from_memory(&png).unwrap().to_rgba8().into_raw();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let (w, h, bytes) = decode_png(&b64).unwrap();
        assert_eq!((w, h), (640, 480));
        assert!(bytes == expected, "decoded pixels differ");
    }

    /// What the bridge sends is `btoa`/`FileReader` output: standard
    /// alphabet, padded, single line. Anything else is refused, not guessed.
    #[test]
    fn only_canonical_standard_base64_is_accepted() {
        let b64 = tiny_png_b64();
        assert!(b64.ends_with('='), "fixture must exercise padding");
        let bad = |s: &str| decode_png(s).unwrap_err();
        let unpadded = b64.trim_end_matches('=');
        assert!(bad(unpadded).starts_with("bad_request: invalid base64"));
        let wrapped = format!("{}\n{}", &b64[..20], &b64[20..]);
        assert!(bad(&wrapped).starts_with("bad_request: invalid base64"));
        let url_safe = base64::engine::general_purpose::URL_SAFE.encode(noisy_png(16, 16));
        assert!(
            url_safe.contains(['-', '_']),
            "fixture must use URL-safe chars"
        );
        assert!(bad(&url_safe).starts_with("bad_request: invalid base64"));
    }

    #[test]
    fn non_canonical_trailing_bits_are_rejected() {
        // "aGVsbG8=" is "hello"; "aGVsbG9=" sets bits the padding says are unused.
        assert!(base64::engine::general_purpose::STANDARD
            .decode("aGVsbG8=")
            .is_ok());
        assert!(decode_png("aGVsbG9=")
            .unwrap_err()
            .starts_with("bad_request: invalid base64"));
    }

    #[test]
    fn exactly_the_size_cap_is_not_too_large() {
        let err = decode_png(&"A".repeat(MAX_B64)).unwrap_err();
        assert!(err.starts_with("bad_request"), "{err}");
    }
}
