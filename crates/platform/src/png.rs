//! Black-and-white PNG images written in memory (one bit per pixel, zlib
//! through `flate2`), for [`crate::qr`].

use std::io::Write;

/// The CRC-32 (IEEE) of `bytes`, as PNG chunks carry it.
///
/// ```
/// assert_eq!(platform::png::crc32(b"IEND"), 0xAE42_6082);
/// assert_eq!(platform::png::crc32(b"123456789"), 0xCBF4_3926);
/// ```
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    let start = out.len();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// The scanlines of a `width` × `height` one-bit image: a filter byte (0)
/// then the pixels packed eight to a byte, most significant first, `1`
/// white.
fn scanlines(width: usize, height: usize, white: impl Fn(usize, usize) -> bool) -> Vec<u8> {
    let row = width.div_ceil(8);
    let mut raw = Vec::with_capacity((row + 1) * height);
    for y in 0..height {
        raw.push(0);
        for byte in 0..row {
            let mut b = 0u8;
            for bit in 0..8 {
                let x = byte * 8 + bit;
                if x < width && white(x, y) {
                    b |= 0x80 >> bit;
                }
            }
            raw.push(b);
        }
    }
    raw
}

/// A `width` × `height` grayscale PNG, one bit per pixel, where
/// `white(x, y)` says which pixels are white.
///
/// ```
/// let png = platform::png::gray(3, 2, |x, y| (x + y) % 2 == 0);
/// assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
/// assert_eq!(&png[12..16], b"IHDR");
/// assert_eq!(&png[16..24], &[0, 0, 0, 3, 0, 0, 0, 2]);
/// assert_eq!(&png[png.len() - 12..], b"\0\0\0\0IEND\xaeB`\x82");
/// ```
pub fn gray(width: usize, height: usize, white: impl Fn(usize, usize) -> bool) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&u32::try_from(width).unwrap_or(u32::MAX).to_be_bytes());
    header.extend_from_slice(&u32::try_from(height).unwrap_or(u32::MAX).to_be_bytes());
    header.extend_from_slice(&[1, 0, 0, 0, 0]);
    chunk(&mut out, *b"IHDR", &header);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let compressed = z.write_all(&scanlines(width, height, white)).and_then(|()| z.finish()).unwrap_or_default();
    chunk(&mut out, *b"IDAT", &compressed);
    chunk(&mut out, *b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn rows_pack_eight_pixels_a_byte_with_a_filter_byte_each() {
        let raw = scanlines(10, 2, |x, y| y == 0 && x != 1 && x != 9);
        assert_eq!(raw, vec![0, 0b1011_1111, 0b1000_0000, 0, 0, 0]);
    }

    #[test]
    fn the_image_data_inflates_to_the_scanlines() {
        let white = |x: usize, y: usize| x == y;
        let png = gray(9, 9, white);
        let len = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let mut inflated = Vec::new();
        flate2::read::ZlibDecoder::new(&png[41..41 + len]).read_to_end(&mut inflated).unwrap();
        assert_eq!(inflated, scanlines(9, 9, white));
        let crc = u32::from_be_bytes(png[41 + len..45 + len].try_into().unwrap());
        assert_eq!(crc, crc32(&png[37..41 + len]), "the chunk's CRC covers its type and data");
        assert_eq!(&png[29..33], &crc32(&png[12..29]).to_be_bytes(), "IHDR's CRC");
    }
}
