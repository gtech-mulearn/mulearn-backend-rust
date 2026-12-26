//! PNG in and out for the voucher card: decodes the background, encodes the drawn card.
//!
//! Ports the image I/O of `utils/karma_voucher.py:generate_karma_voucher`. Django opens
//! `karmacard.png` with Pillow and calls `convert('RGB')`, which drops the alpha channel without
//! compositing it; [`decode`] does the same. Django saves the card as JPEG; [`encode`] writes an
//! 8-bit RGB PNG instead (no JPEG encoder here: an intended difference). Only what the card needs
//! is read: 8-bit RGB or RGBA, non-interlaced, all five row filters; zlib and CRC-32 come from
//! `flate2`.

use std::fmt;
use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};

/// The eight bytes every PNG starts with.
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Most pixels a decoded image may have, so a corrupt header cannot ask for gigabytes.
const MAX_PIXELS: usize = 1 << 24;

/// An 8-bit RGB raster: `height` rows of `width` pixels, three bytes each, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb {
    /// Pixels per row.
    pub width: usize,
    /// Rows.
    pub height: usize,
    /// `width * height * 3` bytes.
    pub pixels: Vec<u8>,
}

/// Why a PNG could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError(&'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PNG decode failed: {}", self.0)
    }
}

impl std::error::Error for DecodeError {}

/// The IHDR fields the decoder needs.
#[derive(Debug, Clone, Copy)]
struct Header {
    width: usize,
    height: usize,
    /// Bytes per pixel: 3 (RGB) or 4 (RGBA).
    channels: usize,
}

/// Decodes an 8-bit RGB or RGBA, non-interlaced PNG to RGB (alpha dropped, as Pillow's
/// `convert('RGB')` does).
pub fn decode(data: &[u8]) -> Result<Rgb, DecodeError> {
    let mut rest = data.strip_prefix(&SIGNATURE).ok_or(DecodeError("not a PNG signature"))?;
    let mut header = None;
    let mut compressed = Vec::new();
    loop {
        let (kind, body, next) = chunk(rest)?;
        match &kind {
            b"IHDR" => header = Some(parse_header(body)?),
            b"IDAT" => compressed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        rest = next;
    }
    let header = header.ok_or(DecodeError("no IHDR chunk"))?;
    let stride = header.width * header.channels;
    let expected = (stride + 1) * header.height;
    let mut raw = Vec::with_capacity(expected);
    ZlibDecoder::new(compressed.as_slice())
        .take(expected as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| DecodeError("bad zlib stream"))?;
    if raw.len() != expected {
        return Err(DecodeError("image data has the wrong length"));
    }
    let unfiltered = unfilter(&raw, stride, header.channels)?;
    let pixels = if header.channels == 3 {
        unfiltered
    } else {
        unfiltered.as_chunks::<4>().0.iter().flat_map(|&[red, green, blue, _]| [red, green, blue]).collect()
    };
    Ok(Rgb { width: header.width, height: header.height, pixels })
}

/// Encodes an RGB raster as an 8-bit RGB PNG, choosing each row's filter by the usual
/// minimum-sum-of-absolute-differences heuristic.
///
/// # Panics
/// If `image.pixels` is not `width * height * 3` bytes long.
pub fn encode(image: &Rgb) -> Vec<u8> {
    encode_raw(image.width, image.height, 3, &image.pixels, None)
}

/// Encodes 8-bit pixels with `channels` bytes each (3 = RGB, 4 = RGBA). `filter` forces one row
/// filter type (0–4) for every row; `None` picks the best per row.
fn encode_raw(width: usize, height: usize, channels: usize, pixels: &[u8], filter: Option<u8>) -> Vec<u8> {
    let stride = width * channels;
    assert_eq!(pixels.len(), stride * height, "pixel buffer does not match the image size");
    let mut filtered = Vec::with_capacity((stride + 1) * height);
    let zero_row = vec![0; stride];
    let mut candidate = Vec::with_capacity(stride);
    let mut best = Vec::with_capacity(stride);
    for row in 0..height {
        let cur = &pixels[row * stride..(row + 1) * stride];
        let prev = if row == 0 { &zero_row[..] } else { &pixels[(row - 1) * stride..row * stride] };
        let mut best_kind = 0;
        let mut best_cost = u64::MAX;
        for kind in filter.map_or(0..=4, |forced| forced..=forced) {
            filter_row(kind, cur, prev, channels, &mut candidate);
            let cost = candidate.iter().map(|&b| u64::from((b as i8).unsigned_abs())).sum();
            if cost < best_cost {
                (best_kind, best_cost) = (kind, cost);
                std::mem::swap(&mut best, &mut candidate);
            }
        }
        filtered.push(best_kind);
        filtered.extend_from_slice(&best);
    }
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
    zlib.write_all(&filtered).expect("writing to a Vec cannot fail");
    let idat = zlib.finish().expect("writing to a Vec cannot fail");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, if channels == 4 { 6 } else { 2 }, 0, 0, 0]);
    let mut out = Vec::with_capacity(idat.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    write_chunk(&mut out, *b"IHDR", &ihdr);
    write_chunk(&mut out, *b"IDAT", &idat);
    write_chunk(&mut out, *b"IEND", &[]);
    out
}

/// A chunk's type, its body, and the bytes after it.
type Chunk<'a> = ([u8; 4], &'a [u8], &'a [u8]);

/// Splits the next chunk off `data`: its type, its body (CRC checked) and the bytes after it.
fn chunk(data: &[u8]) -> Result<Chunk<'_>, DecodeError> {
    const TRUNCATED: DecodeError = DecodeError("truncated chunk");
    let length = data.get(..4).ok_or(TRUNCATED)?;
    let length = u32::from_be_bytes([length[0], length[1], length[2], length[3]]) as usize;
    let end = length.checked_add(8).ok_or(TRUNCATED)?;
    let typed = data.get(4..end).ok_or(TRUNCATED)?;
    let stored = data.get(end..end + 4).ok_or(TRUNCATED)?;
    let mut crc = Crc::new();
    crc.update(typed);
    if crc.sum().to_be_bytes() != stored {
        return Err(DecodeError("chunk CRC mismatch"));
    }
    let kind = [typed[0], typed[1], typed[2], typed[3]];
    Ok((kind, &typed[4..], &data[end + 4..]))
}

/// Appends one chunk (length, type, body, CRC over type and body) to `out`.
fn write_chunk(out: &mut Vec<u8>, kind: [u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(&kind);
    out.extend_from_slice(body);
    let mut crc = Crc::new();
    crc.update(&out[start..]);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

/// Reads IHDR, accepting only 8-bit RGB/RGBA, deflate, standard filtering, no interlace.
fn parse_header(body: &[u8]) -> Result<Header, DecodeError> {
    let &[w0, w1, w2, w3, h0, h1, h2, h3, depth, color, compression, filter, interlace] = body else {
        return Err(DecodeError("IHDR is not 13 bytes"));
    };
    let width = u32::from_be_bytes([w0, w1, w2, w3]) as usize;
    let height = u32::from_be_bytes([h0, h1, h2, h3]) as usize;
    let channels = match (depth, color) {
        (8, 2) => 3,
        (8, 6) => 4,
        _ => return Err(DecodeError("only 8-bit RGB and RGBA are supported")),
    };
    if (compression, filter, interlace) != (0, 0, 0) {
        return Err(DecodeError("unsupported compression, filter method or interlace"));
    }
    if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PIXELS {
        return Err(DecodeError("image size out of range"));
    }
    Ok(Header { width, height, channels })
}

/// Undoes the row filters of `raw` (each row: a filter byte, then `stride` bytes).
fn unfilter(raw: &[u8], stride: usize, channels: usize) -> Result<Vec<u8>, DecodeError> {
    let mut out = vec![0; raw.len() / (stride + 1) * stride];
    let mut prev = vec![0; stride];
    for (line, cur) in raw.chunks_exact(stride + 1).zip(out.chunks_exact_mut(stride)) {
        cur.copy_from_slice(&line[1..]);
        unfilter_row(line[0], cur, &prev, channels)?;
        prev.copy_from_slice(cur);
    }
    Ok(out)
}

/// Reverses filter `kind` on `cur` in place, given the already reconstructed row above (`prev`).
fn unfilter_row(kind: u8, cur: &mut [u8], prev: &[u8], channels: usize) -> Result<(), DecodeError> {
    match kind {
        0 => {}
        1 => (channels..cur.len()).for_each(|i| cur[i] = cur[i].wrapping_add(cur[i - channels])),
        2 => cur.iter_mut().zip(prev).for_each(|(c, &up)| *c = c.wrapping_add(up)),
        3 | 4 => {
            for i in 0..cur.len() {
                let (left, up_left) = if i >= channels { (cur[i - channels], prev[i - channels]) } else { (0, 0) };
                let predicted = if kind == 3 { average(left, prev[i]) } else { paeth(left, prev[i], up_left) };
                cur[i] = cur[i].wrapping_add(predicted);
            }
        }
        _ => return Err(DecodeError("unknown row filter")),
    }
    Ok(())
}

/// Writes row `cur` filtered with `kind` (0 None, 1 Sub, 2 Up, 3 Average, 4 Paeth) into `out`.
fn filter_row(kind: u8, cur: &[u8], prev: &[u8], channels: usize, out: &mut Vec<u8>) {
    out.clear();
    out.extend(cur.iter().enumerate().map(|(i, &byte)| {
        let (left, up_left) = if i >= channels { (cur[i - channels], prev[i - channels]) } else { (0, 0) };
        let predicted = match kind {
            1 => left,
            2 => prev[i],
            3 => average(left, prev[i]),
            4 => paeth(left, prev[i], up_left),
            _ => 0,
        };
        byte.wrapping_sub(predicted)
    }));
}

/// The Average filter's predictor: the floor of the mean of the left and upper bytes.
fn average(left: u8, up: u8) -> u8 {
    left.midpoint(up)
}

/// The Paeth predictor: whichever of left, up and upper-left is closest to `left + up - up_left`.
fn paeth(left: u8, up: u8, up_left: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(up_left);
    let distance = |byte: u8| (estimate - i16::from(byte)).abs();
    let (to_left, to_up, to_up_left) = (distance(left), distance(up), distance(up_left));
    if to_left <= to_up && to_left <= to_up_left {
        left
    } else if to_up <= to_up_left {
        up
    } else {
        up_left
    }
}

#[cfg(test)]
#[path = "png_tests.rs"]
mod tests;
