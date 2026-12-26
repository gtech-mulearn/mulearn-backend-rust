//! Unit tests of [`super`]: round trips through every row filter, chunk CRCs, and the errors a
//! bad file gets instead of a panic.

use super::*;

/// Deterministic pseudo-random bytes (xorshift), so images exercise every filter's arithmetic.
fn noise(len: usize, mut seed: u32) -> Vec<u8> {
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 24) as u8
        })
        .collect()
}

/// Drops every fourth byte: what decoding an RGBA image must return.
fn without_alpha(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>().0.iter().flat_map(|&[red, green, blue, _]| [red, green, blue]).collect()
}

/// A PNG made of the signature and the given chunks.
fn png_of(chunks: &[([u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    for (kind, body) in chunks {
        write_chunk(&mut out, *kind, body);
    }
    out
}

/// A 13-byte IHDR body.
fn ihdr(width: u32, height: u32, depth: u8, color: u8, interlace: u8) -> Vec<u8> {
    let mut body = width.to_be_bytes().to_vec();
    body.extend_from_slice(&height.to_be_bytes());
    body.extend_from_slice(&[depth, color, 0, 0, interlace]);
    body
}

/// zlib-compressed `raw`.
fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn rgba_round_trips_through_every_filter() {
    for (width, height) in [(1, 1), (1, 5), (7, 5), (16, 3)] {
        let rgba = noise(width * height * 4, (width * 31 + height) as u32);
        for kind in 0..=4 {
            let decoded = decode(&encode_raw(width, height, 4, &rgba, Some(kind))).unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert_eq!(decoded.pixels, without_alpha(&rgba), "filter {kind}, {width}x{height}");
        }
    }
}

#[test]
fn rgb_round_trips_through_every_filter_and_the_adaptive_choice() {
    let (width, height) = (9, 6);
    let pixels = noise(width * height * 3, 7);
    for filter in [Some(0), Some(1), Some(2), Some(3), Some(4), None] {
        let decoded = decode(&encode_raw(width, height, 3, &pixels, filter)).unwrap();
        assert_eq!(decoded.pixels, pixels, "filter {filter:?}");
    }
    let image = Rgb { width, height, pixels };
    assert_eq!(decode(&encode(&image)).unwrap(), image);
}

#[test]
fn encode_writes_an_rgb_header_and_picks_cheap_filters() {
    // A horizontal gradient: Sub turns each row into a constant, so it beats None.
    let (width, height) = (32, 4);
    let pixels: Vec<u8> = (0..height).flat_map(|_| (0..width).flat_map(|x| [x as u8 * 8; 3])).collect();
    let png = encode(&Rgb { width, height, pixels: pixels.clone() });
    assert_eq!(png[..8], SIGNATURE);
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(png[16..29], ihdr(32, 4, 8, 2, 0));
    let (kind, idat, _) = chunk(&png[33..]).unwrap();
    assert_eq!(&kind, b"IDAT");
    let mut raw = Vec::new();
    ZlibDecoder::new(idat).read_to_end(&mut raw).unwrap();
    assert!(raw.chunks_exact(width * 3 + 1).all(|row| row[0] != 0), "every row filtered");
    assert_eq!(decode(&png).unwrap().pixels, pixels);
}

#[test]
#[should_panic(expected = "pixel buffer does not match the image size")]
fn encode_rejects_a_mismatched_buffer() {
    encode(&Rgb { width: 2, height: 2, pixels: vec![0; 3] });
}

#[test]
fn filter_and_unfilter_are_inverse_for_every_kind() {
    let (prev, cur) = (noise(24, 3), noise(24, 5));
    for channels in [3, 4] {
        for kind in 0..=4 {
            let mut filtered = Vec::new();
            filter_row(kind, &cur, &prev, channels, &mut filtered);
            unfilter_row(kind, &mut filtered, &prev, channels).unwrap();
            assert_eq!(filtered, cur, "kind {kind}, {channels} channels");
        }
    }
    assert_eq!(unfilter_row(5, &mut [0; 3], &[0; 3], 3), Err(DecodeError("unknown row filter")));
}

#[test]
fn unfilter_reconstructs_rows_top_down() {
    // Row 0 is Sub: its second pixel is the first plus 1. Row 1 is Up with zero deltas: row 0 again.
    let raw = [1, 1, 2, 3, 1, 1, 1, 2, 0, 0, 0, 0, 0, 0];
    assert_eq!(unfilter(&raw, 6, 3).unwrap(), [1, 2, 3, 2, 3, 4, 1, 2, 3, 2, 3, 4]);
}

#[test]
fn predictors_follow_the_spec() {
    assert_eq!(average(1, 2), 1);
    assert_eq!(average(255, 255), 255);
    assert_eq!(paeth(1, 2, 3), 1); // estimate 0: left is nearest
    assert_eq!(paeth(100, 50, 100), 50); // estimate 50: up
    assert_eq!(paeth(10, 20, 15), 15); // estimate 15: upper-left
    assert_eq!(paeth(7, 7, 7), 7); // ties go to left
    assert_eq!(paeth(9, 5, 7), 7); // estimate 7: left and up both 2 away, upper-left 0
    assert_eq!(paeth(5, 9, 8), 5); // estimate 6: left 1 away beats up 3 and upper-left 2
    assert_eq!(paeth(9, 6, 8), 6); // estimate 7: up 1 away, left 2 away, upper-left 1 away (tie: up)
}

#[test]
fn chunks_carry_their_crc() {
    let mut out = Vec::new();
    write_chunk(&mut out, *b"IEND", &[]);
    assert_eq!(out, [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
    out.push(9);
    let (kind, body, rest) = chunk(&out).unwrap();
    assert_eq!((kind, body, rest), (*b"IEND", &[][..], &[9][..]));
    out[5] = b'X';
    assert_eq!(chunk(&out), Err(DecodeError("chunk CRC mismatch")));
    assert_eq!(chunk(&out[..10]), Err(DecodeError("truncated chunk")));
    assert_eq!(chunk(&[0xFF, 0xFF, 0xFF, 0xFF, 0]), Err(DecodeError("truncated chunk")));
}

#[test]
fn ancillary_chunks_are_skipped() {
    let raw = [0, 1, 2, 3];
    let png =
        png_of(&[(*b"IHDR", &ihdr(1, 1, 8, 2, 0)), (*b"tEXt", b"k\0v"), (*b"IDAT", &zlib(&raw)), (*b"IEND", &[])]);
    assert_eq!(decode(&png).unwrap().pixels, [1, 2, 3]);
}

#[test]
fn split_idat_chunks_are_joined() {
    let compressed = zlib(&[0, 1, 2, 3, 0, 4, 5, 6]);
    let (a, b) = compressed.split_at(3);
    let png = png_of(&[(*b"IHDR", &ihdr(1, 2, 8, 2, 0)), (*b"IDAT", a), (*b"IDAT", b), (*b"IEND", &[])]);
    assert_eq!(decode(&png).unwrap().pixels, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn bad_files_are_errors_not_panics() {
    let idat = zlib(&[0, 1, 2, 3]);
    let with = |header: &[u8], data: &[u8]| png_of(&[(*b"IHDR", header), (*b"IDAT", data), (*b"IEND", &[])]);
    let good = ihdr(1, 1, 8, 2, 0);
    let cases: [(Vec<u8>, &str); 13] = [
        (b"GIF89a".to_vec(), "not a PNG signature"),
        (SIGNATURE.to_vec(), "truncated chunk"),
        (png_of(&[(*b"IDAT", &idat), (*b"IEND", &[])]), "no IHDR chunk"),
        (with(&ihdr(1, 1, 16, 2, 0), &idat), "only 8-bit RGB and RGBA are supported"),
        (with(&ihdr(1, 1, 8, 3, 0), &idat), "only 8-bit RGB and RGBA are supported"),
        (with(&ihdr(1, 1, 8, 2, 1), &idat), "unsupported compression, filter method or interlace"),
        (with(&ihdr(0, 1, 8, 2, 0), &idat), "image size out of range"),
        (with(&ihdr(1 << 13, 1 << 13, 8, 2, 0), &idat), "image size out of range"),
        (with(&good[..12], &idat), "IHDR is not 13 bytes"),
        (with(&good, &zlib(&[9, 1, 2, 3])), "unknown row filter"),
        (with(&good, &zlib(&[0, 1, 2])), "image data has the wrong length"),
        (with(&good, &zlib(&[0, 1, 2, 3, 4])), "image data has the wrong length"),
        (with(&good, b"not zlib"), "bad zlib stream"),
    ];
    for (data, message) in cases {
        assert_eq!(decode(&data), Err(DecodeError(message)), "{message}");
    }
    assert_eq!(DecodeError("x").to_string(), "PNG decode failed: x");
}
