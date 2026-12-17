use super::invalid;
use virse_api::Result;

fn be32(b: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        b.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn le32(b: &[u8], offset: usize) -> Option<u32> {
    be32(b, offset).map(u32::swap_bytes)
}
fn le16(b: &[u8], offset: usize) -> Option<u32> {
    Some(u16::from_le_bytes(b.get(offset..offset + 2)?.try_into().ok()?).into())
}

fn avif(b: &[u8]) -> bool {
    if b.get(4..8) != Some(b"ftyp") {
        return false;
    }
    match b.get(8..12) {
        Some(b"avif" | b"avis") => true,
        Some(b"mif1" | b"msf1" | b"heif") => {
            let end = be32(b, 0).filter(|n| (16..=256).contains(n)).unwrap_or(64) as usize;
            b.get(16..end.min(b.len())).is_some_and(|brands| {
                brands
                    .chunks_exact(4)
                    .any(|s| matches!(s, b"avif" | b"avis"))
            })
        }
        _ => false,
    }
}

// Creator uploads use content signatures even if the original filename is extensionless.
pub(crate) fn image_mime(b: &[u8]) -> Result<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("image/png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Ok("image/jpeg")
    } else if matches!(b.get(..6), Some(b"GIF87a" | b"GIF89a")) {
        Ok("image/gif")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Ok("image/webp")
    } else if b.starts_with(b"BM")
        && b.get(6..10) == Some(&[0; 4])
        && matches!(le32(b, 14), Some(12 | 16 | 40 | 52 | 56 | 64 | 108 | 124))
    {
        Ok("image/bmp")
    } else if avif(b) {
        Ok("image/avif")
    } else {
        Err(invalid(
            "Creator covers require JPEG, PNG, GIF, WebP, BMP or AVIF images. Use cover validate for video or HTML",
        ))
    }
}

fn jpeg(mut b: &[u8]) -> Option<(u32, u32)> {
    b = b.get(2..)?;
    while b.starts_with(&[0xff]) {
        let marker = b.iter().position(|&v| v != 0xff)?;
        let kind = b[marker];
        b = b.get(marker + 1..)?;
        let len = usize::from(u16::from_be_bytes(b.get(..2)?.try_into().ok()?));
        if len < 2 || len > b.len() {
            return None;
        }
        if matches!(kind, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) && len >= 8 {
            let word = |i| u32::from(u16::from_be_bytes([b[i], b[i + 1]]));
            return Some((word(5), word(3)));
        }
        b = &b[len..];
    }
    None
}

// Only inspect dimensions and container headers locally. Full decoding happens on upload.
fn header(b: &[u8], mime: &str) -> Option<(u32, u32)> {
    match mime {
        "image/png" if b.get(12..16)? == b"IHDR" && b.windows(4).any(|v| v == b"IEND") => {
            Some((be32(b, 16)?, be32(b, 20)?))
        }
        "image/jpeg" if b.windows(2).any(|v| v == b"\xff\xd9") => jpeg(b),
        "image/gif" if b.len() > 13 && b.contains(&0x3b) => Some((le16(b, 6)?, le16(b, 8)?)),
        "image/bmp" if le32(b, 14)? == 12 => Some((le16(b, 18)?, le16(b, 20)?)),
        "image/bmp" => Some((le32(b, 18)?, (le32(b, 22)? as i32).unsigned_abs())),
        "image/avif" => {
            let i = b.windows(4).position(|v| v == b"ispe")?;
            Some((be32(b, i + 8)?, be32(b, i + 12)?))
        }
        "image/webp" => match b.get(12..16)? {
            b"VP8 " if b.get(23..26)? == b"\x9d\x01\x2a" => {
                Some((le16(b, 26)? & 0x3fff, le16(b, 28)? & 0x3fff))
            }
            b"VP8L" if *b.get(20)? == 0x2f => {
                let bits = le32(b, 21)?;
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some(((le32(b, 24)? & 0xffffff) + 1, (le32(b, 26)? >> 8) + 1)),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn dimensions(b: &[u8], mime: &str) -> Result<(u32, u32)> {
    header(b, mime)
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| invalid("Cannot read cover image dimensions or file is truncated"))
}
