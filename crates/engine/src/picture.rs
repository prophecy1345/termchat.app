//! Received images, viewed on a tap (ADR-044): decoded here and nowhere
//! else, in Rust, within fixed limits, and scaled down for the screen. The
//! apps never hand an image to a system decoder.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};
use zeroize::Zeroizing;

/// Input: the document limit (ADR-043).
const MAX_INPUT: usize = termchat_proto::MAX_LARGE_FILE_BYTES as usize;
const MAX_SIDE: u32 = 8_192;
pub const MAX_PIXELS: u64 = 40_000_000;
const MAX_ALLOC: u64 = 256 << 20;
/// The longest side the apps get: enough for any screen.
pub const MAX_SHOWN: u32 = 2_560;
pub const AI_INPUT: usize = 10 << 20;
pub const AI_SIDE: u32 = 2_048;
pub const AI_OUTPUT: usize = 2 << 20;

/// What a viewer draws: RGBA, 4 bytes a pixel. `decode` leaves the alpha
/// unmultiplied for the desktop; `decode_android` premultiplies it for an
/// Android bitmap. Wiped when dropped; no `Debug`, so it never lands in a log.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Zeroizing<Vec<u8>>,
}

impl Picture {
    /// Gives the pixel vector to the FFI boundary without a second copy.
    /// UniFFI takes it as a plain `Vec`, so it is freed but not wiped, as the
    /// `to_vec()` copy it replaces was.
    pub fn take_rgba(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.rgba)
    }
}

/// A PNG, JPEG, GIF or WebP signature at the start: the only formats
/// decoded. Reads a few bytes, decodes nothing.
pub fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

fn format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', ..] => Some(ImageFormat::Gif),
        [b'R', b'I', b'F', b'F', ..] => Some(ImageFormat::WebP),
        _ => None,
    }
}

fn premultiply(raw: &mut [u8]) {
    for px in raw.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        for channel in &mut px[..3] {
            *channel = ((u32::from(*channel) * a + 127) / 255) as u8;
        }
    }
}

fn decode_image(
    bytes: &[u8],
    input: usize,
    side: u32,
    max_pixels: u64,
    premultiply_alpha: bool,
) -> Result<DynamicImage, String> {
    const CANNOT: &str = "this image cannot be used";
    if bytes.len() > input || !is_image(bytes) {
        return Err(CANNOT.into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format(bytes).ok_or(CANNOT)?);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| CANNOT)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > max_pixels {
        return Err(CANNOT.into());
    }
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| CANNOT)?;
    // Premultiply before shrinking, so a transparent pixel's colour does not
    // bleed into the average, but only in place: any other layout would need
    // a second full-size buffer, so it is premultiplied after shrinking.
    let mut late = false;
    if premultiply_alpha && img.color().has_alpha() {
        match img.as_mut_rgba8() {
            Some(rgba) => premultiply(rgba),
            None => late = true,
        }
    }
    // Shrink first, then turn: `thumbnail` averages in integers, where
    // `resize` kept a float copy (~200 MB at the limits), and turning the
    // small image copies it, not the full one.
    if img.width() > side || img.height() > side {
        img = img.thumbnail(side, side);
    }
    if late {
        let mut rgba = img.into_rgba8();
        premultiply(&mut rgba);
        img = DynamicImage::ImageRgba8(rgba);
    }
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}

fn decode_impl(bytes: &[u8], max_pixels: u64, premultiply: bool) -> Result<Picture, String> {
    let max_pixels = max_pixels.min(MAX_PIXELS);
    let img = decode_image(bytes, MAX_INPUT, MAX_SHOWN, max_pixels, premultiply)
        .map_err(|_| "this image cannot be shown")?;
    let rgba = img.into_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    let raw = rgba.into_raw();
    Ok(Picture {
        width,
        height,
        rgba: Zeroizing::new(raw),
    })
}

/// Decodes a received image within the limits, upright, its first frame, at
/// most `MAX_SHOWN` on the longest side, with alpha unmultiplied (desktop).
pub fn decode(bytes: &[u8], max_pixels: u64) -> Result<Picture, String> {
    decode_impl(bytes, max_pixels, false)
}

/// The same for Android's bitmap, which takes premultiplied RGBA bytes.
pub fn decode_android(bytes: &[u8], max_pixels: u64) -> Result<Picture, String> {
    decode_impl(bytes, max_pixels, true)
}

pub struct AiImage {
    pub mime: &'static str,
    pub bytes: Zeroizing<Vec<u8>>,
}

/// An AI image is newly encoded pixels only: no metadata container survives.
pub fn prepare_ai(bytes: &[u8]) -> Result<AiImage, String> {
    let img = decode_image(bytes, AI_INPUT, AI_SIDE, MAX_PIXELS, false)?;
    encode_ai(img.into_rgba8(), false)
}

/// ADR-102: a book's picture, decoded once within the viewer's limits and
/// written anew by our own encoder; that is all that is kept of it.
pub fn reencode(bytes: &[u8]) -> Result<AiImage, String> {
    let img = decode_image(bytes, MAX_INPUT, AI_SIDE, MAX_PIXELS, false)?;
    encode_ai(img.into_rgba8(), true)
}

/// ADR-103: whether `reencode` could have made it, by its first bytes: these
/// come from another device of ours, and nothing is decoded here.
pub(crate) fn is_kept(bytes: &[u8]) -> bool {
    bytes.len() <= AI_OUTPUT
        && sides(bytes)
            .is_some_and(|(a, b)| (1..=AI_SIDE).contains(&a) && (1..=AI_SIDE).contains(&b))
}

/// Width and height, by the header alone.
pub fn sides(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => png_sides(bytes),
        [0xff, 0xd8, ..] => jpeg_sides(bytes),
        _ => None,
    }
}

fn png_sides(bytes: &[u8]) -> Option<(u32, u32)> {
    let side = |at: usize| Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?));
    (bytes.get(12..16)? == b"IHDR").then_some((side(16)?, side(20)?))
}

/// From the frame header, past the segments before it.
fn jpeg_sides(bytes: &[u8]) -> Option<(u32, u32)> {
    let two = |at: usize| Some(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?));
    let mut at = 2;
    loop {
        let [0xff, marker] = *bytes.get(at..)?.first_chunk()? else {
            return None;
        };
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            return Some((two(at + 7)?.into(), two(at + 5)?.into()));
        }
        // Its length counts itself: at least these two bytes, so this ends.
        let len = two(at + 2)?;
        at += 2 + usize::from(len.max(2));
    }
}

/// As `reencode`, from pixels the Android isolated decoder made: premultiplied
/// RGBA, at most `MAX_SHOWN` a side. Its answer is not trusted: the size is
/// checked here, and the pixels are only shrunk and encoded, never decoded.
/// `book`: for the shelf, not for an AI contact.
pub fn prepare_ai_pixels(mut picture: Picture, book: bool) -> Result<AiImage, String> {
    const CANNOT: &str = "this image cannot be used";
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || w > MAX_SHOWN || h > MAX_SHOWN {
        return Err(CANNOT.into());
    }
    let mut raw = picture.take_rgba();
    unpremultiply(&mut raw);
    // `from_raw` checks the length against the size.
    let Some(rgba) = image::RgbaImage::from_raw(w, h, raw) else {
        return Err(CANNOT.into());
    };
    let mut img = DynamicImage::ImageRgba8(rgba);
    if w > AI_SIDE || h > AI_SIDE {
        img = img.thumbnail(AI_SIDE, AI_SIDE);
    }
    encode_ai(img.into_rgba8(), book)
}

fn unpremultiply(raw: &mut [u8]) {
    for px in raw.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a == 0 || a == 255 {
            continue;
        }
        for channel in &mut px[..3] {
            *channel = ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

/// Too large for `AI_OUTPUT`: refused for an AI contact (ADR-059), while a
/// `book` keeps it on white and with more loss (ADR-102).
fn encode_ai(mut rgba: image::RgbaImage, book: bool) -> Result<AiImage, String> {
    const CANNOT: &str = "this image cannot be used";
    const TOO_LARGE: &str = "prepared image is larger than 2 MiB";
    if rgba.pixels().any(|p| p.0[3] != u8::MAX) {
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|_| CANNOT)?;
        if out.len() <= AI_OUTPUT {
            return Ok(AiImage {
                mime: "image/png",
                bytes: Zeroizing::new(out),
            });
        }
        if !book {
            return Err(TOO_LARGE.into());
        }
        // Scanned pages are often saved so: as a JPEG they fit, on white.
        for p in rgba.pixels_mut() {
            let a = u32::from(p.0[3]);
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
        }
    }
    let rgb = DynamicImage::ImageRgba8(rgba).into_rgb8();
    let qualities: &[u8] = if book { &[90, 75] } else { &[90] };
    for &quality in qualities {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|_| CANNOT)?;
        if out.len() <= AI_OUTPUT {
            return Ok(AiImage {
                mime: "image/jpeg",
                bytes: Zeroizing::new(out),
            });
        }
    }
    Err(TOO_LARGE.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, codecs::png::PngEncoder};

    fn png(w: u32, h: u32) -> Vec<u8> {
        let pixels: Vec<u8> = (0..w * h * 4).map(|n| (n % 251) as u8).collect();
        png_rgba(w, h, &pixels)
    }

    /// Real books (tolstoy.ru) hold scans as large transparent PNGs, which
    /// were left out as too large.
    #[test]
    fn a_large_transparent_picture_goes_on_white() {
        let (w, h) = (1300, 1600);
        let mut state = 1u32;
        let mut pixels = Vec::new();
        for _ in 0..w * h {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grey = 180 + (state >> 26) as u8;
            pixels.extend([grey, grey ^ 1, grey ^ 2, 255]);
        }
        pixels[..4].copy_from_slice(&[0, 0, 0, 0]);
        let png = png_rgba(w, h, &pixels);
        assert!(prepare_ai(&png).is_err(), "ADR-059 sends no such picture");
        let made = reencode(&png).unwrap();
        assert_eq!(made.mime, "image/jpeg");
        assert!(made.bytes.len() <= AI_OUTPUT);
        // The way a phone does it.
        let shown = decode_android(&png, u64::MAX).unwrap();
        assert_eq!(prepare_ai_pixels(shown, true).unwrap().mime, "image/jpeg");
        let back = image::load_from_memory(&made.bytes).unwrap().into_rgb8();
        assert_eq!(back.dimensions(), (w, h));
        assert!(back.get_pixel(0, 0).0[0] > 150, "not on white");
    }

    fn png_rgba(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(pixels, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[test]
    fn a_turned_photo_is_shrunk_then_turned() {
        // JPEG with EXIF orientation 6: turn 90° clockwise to show it.
        let (w, h) = (3000, 1000);
        let rgb: Vec<u8> = (0..w * h * 3).map(|n| (n % 251) as u8).collect();
        let mut out = Vec::new();
        let mut jpeg = image::codecs::jpeg::JpegEncoder::new(&mut out);
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([6, 0, 0, 0, 0, 0, 0, 0]);
        jpeg.set_exif_metadata(exif).unwrap();
        jpeg.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let shown = decode(&out, MAX_PIXELS).unwrap();
        assert_eq!((shown.width, shown.height), (853, MAX_SHOWN));
        assert_eq!(shown.rgba.len(), 853 * MAX_SHOWN as usize * 4);
    }

    /// A PNG header claiming `w` × `h`, with no pixel data behind it.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        // CRC-32 (IEEE), bit by bit: PNG checks it before reading the size.
        let mut crc = !0u32;
        for &byte in &ihdr {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        let crc = !crc;
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&crc.to_be_bytes());
        out
    }

    #[test]
    fn ai_preparation_reencodes_without_metadata() {
        let (w, h) = (3000, 1000);
        let rgb: Vec<u8> = (0..w * h * 3).map(|n| (n % 251) as u8).collect();
        let mut jpeg_bytes = Vec::new();
        let mut jpeg = image::codecs::jpeg::JpegEncoder::new(&mut jpeg_bytes);
        let mut exif = b"II*\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00".to_vec();
        exif.extend([6, 0, 0, 0, 0, 0, 0, 0]);
        jpeg.set_exif_metadata(exif).unwrap();
        jpeg.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let prepared = prepare_ai(&jpeg_bytes).unwrap();
        assert_eq!(prepared.mime, "image/jpeg");
        assert!(!prepared.bytes.windows(4).any(|w| w == b"Exif"));
        let out = image::load_from_memory(&prepared.bytes).unwrap();
        assert_eq!((out.width(), out.height()), (683, AI_SIDE));
    }

    #[test]
    fn ai_preparation_keeps_alpha_as_png() {
        let prepared = prepare_ai(&png(3, 2)).unwrap();
        assert_eq!(prepared.mime, "image/png");
        let out = image::load_from_memory(&prepared.bytes).unwrap();
        assert_eq!((out.width(), out.height()), (3, 2));
        assert!(prepare_ai(&png(1, 1)[..0]).is_err());
    }

    #[test]
    fn ai_pixels_from_the_decoder_are_checked_shrunk_and_unpremultiplied() {
        let pic = |w: u32, h: u32, rgba: Vec<u8>| Picture {
            width: w,
            height: h,
            rgba: Zeroizing::new(rgba),
        };
        // Half-transparent red, premultiplied as the decoder sends it.
        let prepared = prepare_ai_pixels(pic(1, 1, vec![128, 0, 0, 128]), false).unwrap();
        assert_eq!(prepared.mime, "image/png");
        let out = image::load_from_memory(&prepared.bytes)
            .unwrap()
            .into_rgba8();
        assert_eq!(out.get_pixel(0, 0).0, [255, 0, 0, 128]);

        let wide = pic(MAX_SHOWN, 10, vec![255; MAX_SHOWN as usize * 10 * 4]);
        let prepared = prepare_ai_pixels(wide, false).unwrap();
        assert_eq!(prepared.mime, "image/jpeg");
        let out = image::load_from_memory(&prepared.bytes).unwrap();
        assert_eq!(out.width(), AI_SIDE);

        // An answer that lies about its size is refused, not trusted.
        assert!(prepare_ai_pixels(pic(2, 2, vec![0; 12]), false).is_err());
        assert!(prepare_ai_pixels(pic(0, 1, Vec::new()), false).is_err());
        let big = MAX_SHOWN + 1;
        assert!(prepare_ai_pixels(pic(big, 1, vec![0; big as usize * 4]), false).is_err());
    }

    #[test]
    fn signatures_only() {
        assert!(is_image(&png(1, 1)));
        assert!(is_image(b"\xff\xd8\xff\xe0rest"));
        assert!(is_image(b"GIF89a..."));
        assert!(is_image(b"RIFF\0\0\0\0WEBPVP8 "));
        for not in [
            &b""[..],
            b"%PDF-1.7",
            b"RIFF\0\0\0\0WAVE",
            b"GIF8",
            b"\x89PNX",
        ] {
            assert!(!is_image(not));
        }
    }

    #[test]
    fn decodes_and_fits_the_screen() {
        let p = decode(&png(3, 2), MAX_PIXELS).unwrap();
        assert_eq!((p.width, p.height, p.rgba.len()), (3, 2, 24));
        assert_eq!(&p.rgba[..4], &[0, 1, 2, 3]);
        let big = decode(&png(MAX_SHOWN + 440, 300), MAX_PIXELS).unwrap();
        assert_eq!(big.width, MAX_SHOWN);
        assert!(big.height < 300);
    }

    #[test]
    fn an_explicit_pixel_limit_bounds_the_decode() {
        assert!(decode(&png(3, 2), 6).is_ok());
        assert!(decode(&png(4, 2), 6).is_err());
        assert!(decode(&png(4, 2), 8).is_ok());
    }

    #[test]
    fn android_pixels_are_premultiplied_and_desktop_pixels_are_not() {
        let source = [
            200, 100, 50, 128, // half-transparent colour
            250, 1, 7, 0, // fully transparent colour goes to zero
            9, 250, 255, 255, // opaque does not change
        ];
        let bytes = png_rgba(3, 1, &source);
        let plain = decode(&bytes, MAX_PIXELS).unwrap();
        assert_eq!(&plain.rgba[..], &source);
        let android = decode_android(&bytes, MAX_PIXELS).unwrap();
        assert_eq!(
            &android.rgba[..],
            &[100, 50, 25, 128, 0, 0, 0, 0, 9, 250, 255, 255]
        );
    }

    #[test]
    fn grey_with_alpha_is_premultiplied_too() {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&[200, 128], 1, 1, image::ExtendedColorType::La8)
            .unwrap();
        let android = decode_android(&out, MAX_PIXELS).unwrap();
        assert_eq!(&android.rgba[..], &[100, 100, 100, 128]);
    }

    #[test]
    fn refuses_what_is_not_an_image_or_too_big() {
        let cannot = Err("this image cannot be shown".to_string());
        let as_err = |r: Result<Picture, String>| r.map(|_| ());
        assert_eq!(as_err(decode(b"%PDF-1.7", MAX_PIXELS)), cannot.clone());
        // A signature, then garbage, or cut short.
        assert_eq!(
            as_err(decode(b"\x89PNG\r\n\x1a\ngarbage", MAX_PIXELS)),
            cannot.clone()
        );
        let whole = png(4, 4);
        assert_eq!(
            as_err(decode(&whole[..whole.len() - 20], MAX_PIXELS)),
            cannot.clone()
        );
        // Headers that ask for too much never get their pixels allocated.
        assert_eq!(
            as_err(decode(&png_header(MAX_SIDE + 1, 1), MAX_PIXELS)),
            cannot.clone()
        );
        assert_eq!(
            as_err(decode(&png_header(8_000, 8_000), MAX_PIXELS)),
            cannot.clone()
        );
        assert_eq!(as_err(decode(&png_header(0, 5), MAX_PIXELS)), cannot);
    }
}
