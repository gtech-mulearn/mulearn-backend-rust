//! QR codes (ISO/IEC 18004) of a byte string, built in memory, and drawn
//! as a PNG by [`QrCode::png`] ([`crate::png`]). Byte mode only, any of
//! the four error-correction levels, versions 1 to 40; the mask with the
//! lowest penalty score is chosen as the standard says.
//!
//! Its modules match Python's `qrcode` package (which Django's share route
//! used) module for module for the same data, level, version and mask: the
//! tests carry matrices that package drew.

/// How much of the code may be damaged and still read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ecc {
    /// About 7 %.
    Low,
    /// About 15 %.
    Medium,
    /// About 25 %.
    Quartile,
    /// About 30 %.
    High,
}

impl Ecc {
    const fn index(self) -> usize {
        self as usize
    }

    /// The two format bits of the level.
    const fn format_bits(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Medium => 0,
            Self::Quartile => 3,
            Self::High => 2,
        }
    }
}

/// ECC codewords per block, by level and version (index 0 unused).
const ECC_PER_BLOCK: [[u8; 41]; 4] = [
    [
        0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

/// Error-correction blocks, by level and version (index 0 unused).
const BLOCKS: [[u8; 41]; 4] = [
    [
        0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18,
        19, 19, 20, 21, 22, 24, 25,
    ],
    [
        0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29,
        31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40,
        43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45,
        48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

/// The data does not fit in a version 40 code of the level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLong;

/// A finished code: `size` × `size` modules, `true` dark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    version: usize,
    size: usize,
    mask: u8,
    modules: Vec<bool>,
}

/// Raw modules for data and ECC in a code of `ver` (all but the function
/// patterns, the format and the version bits).
fn raw_modules(ver: usize) -> usize {
    let mut n = (16 * ver + 128) * ver + 64;
    if ver >= 2 {
        let align = ver / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if ver >= 7 {
            n -= 36;
        }
    }
    n
}

/// Data codewords of a code of `ver` and `ecc`.
///
/// ```
/// use platform::qr::{Ecc, data_codewords};
/// assert_eq!((data_codewords(1, Ecc::Medium), data_codewords(40, Ecc::Low), data_codewords(40, Ecc::High)), (16, 2956, 1276));
/// ```
pub fn data_codewords(ver: usize, ecc: Ecc) -> usize {
    raw_modules(ver) / 8 - usize::from(ECC_PER_BLOCK[ecc.index()][ver]) * usize::from(BLOCKS[ecc.index()][ver])
}

/// Where the alignment patterns' centres are on each axis.
///
/// ```
/// use platform::qr::alignment_positions;
/// assert_eq!(alignment_positions(1), Vec::<usize>::new());
/// assert_eq!(alignment_positions(7), vec![6, 22, 38]);
/// assert_eq!(alignment_positions(32), vec![6, 34, 60, 86, 112, 138]);
/// ```
pub fn alignment_positions(ver: usize) -> Vec<usize> {
    if ver == 1 {
        return Vec::new();
    }
    let n = ver / 7 + 2;
    let step = (ver * 8 + n * 3 + 5) / (n * 4 - 4) * 2;
    let size = ver * 4 + 17;
    let mut out: Vec<usize> = (0..n - 1).map(|i| size - 7 - i * step).collect();
    out.push(6);
    out.reverse();
    out
}

/// Multiplication in GF(2^8) modulo x^8 + x^4 + x^3 + x^2 + 1.
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u16 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= u16::from((y >> i) & 1) * u16::from(x);
    }
    (z & 0xFF) as u8
}

/// The Reed-Solomon generator of `degree`, highest coefficient left out.
fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut out = vec![0u8; degree];
    out[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            out[j] = gf_mul(out[j], root);
            if j + 1 < degree {
                out[j] ^= out[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    out
}

/// The ECC codewords of `data` for `divisor`.
fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ out.remove(0);
        out.push(0);
        for (x, &y) in out.iter_mut().zip(divisor) {
            *x ^= gf_mul(y, factor);
        }
    }
    out
}

/// The data codewords of `bytes` in byte mode for a code of `ver`: mode,
/// count, data, terminator, then the 0xEC 0x11 pad.
fn data_bits(bytes: &[u8], ver: usize, capacity: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(capacity * 8);
    let mut put = |value: usize, len: usize| bits.extend((0..len).rev().map(|i| (value >> i) & 1 == 1));
    put(0b0100, 4);
    put(bytes.len(), if ver < 10 { 8 } else { 16 });
    for &b in bytes {
        put(usize::from(b), 8);
    }
    let terminator = (capacity * 8 - bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, terminator));
    bits.extend(std::iter::repeat_n(false, (8 - bits.len() % 8) % 8));
    let mut out: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b))).collect();
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if out.len() >= capacity {
            break;
        }
        out.push(pad);
    }
    out
}

/// `data` split into blocks, each with its ECC, interleaved.
fn with_ecc(data: &[u8], ver: usize, ecc: Ecc) -> Vec<u8> {
    let blocks = usize::from(BLOCKS[ecc.index()][ver]);
    let ecc_len = usize::from(ECC_PER_BLOCK[ecc.index()][ver]);
    let raw = raw_modules(ver) / 8;
    let short = blocks - raw % blocks;
    let short_len = raw / blocks;
    let divisor = rs_divisor(ecc_len);
    let mut out_blocks: Vec<Vec<u8>> = Vec::with_capacity(blocks);
    let mut k = 0;
    for i in 0..blocks {
        let len = short_len - ecc_len + usize::from(i >= short);
        let mut block = data[k..k + len].to_vec();
        k += len;
        let check = rs_remainder(&block, &divisor);
        if i < short {
            block.push(0);
        }
        block.extend(check);
        out_blocks.push(block);
    }
    let mut out = Vec::with_capacity(raw);
    for i in 0..out_blocks[0].len() {
        for (j, block) in out_blocks.iter().enumerate() {
            if i != short_len - ecc_len || j >= short {
                out.push(block[i]);
            }
        }
    }
    out
}

/// Whether mask `mask` inverts the module at `(x, y)`.
fn masked(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => (x / 3 + y / 2).is_multiple_of(2),
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3).is_multiple_of(2),
        _ => ((x + y) % 2 + x * y % 3).is_multiple_of(2),
    }
}

mod draw;

impl QrCode {
    /// The smallest code of `ecc` holding `data`, with the best mask.
    ///
    /// ```
    /// use platform::qr::{Ecc, QrCode};
    /// let qr = QrCode::encode(b"https://app.mulearn.org/profile/a@mulearn", Ecc::Medium).unwrap();
    /// assert_eq!((qr.version(), qr.size()), (3, 29));
    /// assert!(qr.dark(0, 0) && !qr.dark(7, 0));
    /// ```
    ///
    /// # Errors
    /// [`TooLong`] when no version holds it.
    pub fn encode(data: &[u8], ecc: Ecc) -> Result<Self, TooLong> {
        Self::encode_masked(data, ecc, None)
    }

    /// [`encode`](Self::encode) with the mask given (0 to 7), or the best
    /// one when `None`.
    ///
    /// # Errors
    /// [`TooLong`] when no version holds it.
    pub fn encode_masked(data: &[u8], ecc: Ecc, mask: Option<u8>) -> Result<Self, TooLong> {
        let need = |ver: usize| 4 + if ver < 10 { 8 } else { 16 } + data.len() * 8;
        let ver = (1..=40).find(|&v| need(v) <= data_codewords(v, ecc) * 8).ok_or(TooLong)?;
        let codewords = with_ecc(&data_bits(data, ver, data_codewords(ver, ecc)), ver, ecc);
        Ok(draw::Canvas::new(ver).finish(&codewords, ecc, mask))
    }

    /// The version (1 to 40).
    pub fn version(&self) -> usize {
        self.version
    }

    /// Modules per side.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The mask used (0 to 7).
    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Whether the module at column `x`, row `y` is dark.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    /// The code as a black-on-white PNG: `scale` pixels per module and a
    /// light border of `border` modules (Python `qrcode`'s defaults: 10
    /// and 4).
    pub fn png(&self, scale: usize, border: usize) -> Vec<u8> {
        let side = (self.size + 2 * border) * scale;
        crate::png::gray(side, side, |px, py| {
            let (x, y) = (px / scale, py / scale);
            let inside = (border..border + self.size).contains(&x) && (border..border + self.size).contains(&y);
            !(inside && self.dark(x - border, y - border))
        })
    }
}

#[cfg(test)]
mod tests;
