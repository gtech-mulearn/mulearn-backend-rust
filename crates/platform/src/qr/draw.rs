//! Drawing a code: the function patterns, the codewords in their zigzag,
//! the mask and the format and version bits; and the penalty score that
//! picks the mask.

use super::{Ecc, QrCode, alignment_positions, masked};

const N1: i64 = 3;
const N2: i64 = 3;
const N3: i64 = 40;
const N4: i64 = 10;

/// A code being drawn: its modules and which of them are function modules.
pub(super) struct Canvas {
    version: usize,
    size: usize,
    modules: Vec<bool>,
    function: Vec<bool>,
}

fn bit(value: u32, i: usize) -> bool {
    (value >> i) & 1 == 1
}

impl Canvas {
    /// A blank code of `version` with its function patterns drawn.
    pub(super) fn new(version: usize) -> Self {
        let size = version * 4 + 17;
        let mut c = Self { version, size, modules: vec![false; size * size], function: vec![false; size * size] };
        for i in 0..size {
            c.set(6, i, i % 2 == 0);
            c.set(i, 6, i % 2 == 0);
        }
        c.finder(3, 3);
        c.finder(size - 4, 3);
        c.finder(3, size - 4);
        let at = alignment_positions(version);
        let n = at.len();
        for (i, &x) in at.iter().enumerate() {
            for (j, &y) in at.iter().enumerate() {
                let corner = (i == 0 && (j == 0 || j == n - 1)) || (i == n - 1 && j == 0);
                if !corner {
                    c.alignment(x, y);
                }
            }
        }
        c.format(Ecc::Low, 0);
        c.version_bits();
        c
    }

    /// The code with `codewords` drawn and masked by `mask`, or by the mask
    /// with the lowest penalty when `None`.
    pub(super) fn finish(mut self, codewords: &[u8], ecc: Ecc, mask: Option<u8>) -> QrCode {
        self.codewords(codewords);
        let mask = mask.unwrap_or_else(|| {
            (0..8)
                .min_by_key(|&m| {
                    self.apply(m);
                    self.format(ecc, m);
                    let score = penalty(&self.modules, self.size);
                    self.apply(m);
                    score
                })
                .unwrap_or(0)
        });
        self.apply(mask);
        self.format(ecc, mask);
        QrCode { version: self.version, size: self.size, mask, modules: self.modules }
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        self.modules[i] = dark;
        self.function[i] = true;
    }

    fn finder(&mut self, x: usize, y: usize) {
        for dy in -4i64..=4 {
            for dx in -4i64..=4 {
                let (xx, yy) = (x as i64 + dx, y as i64 + dy);
                let inside = (0..self.size as i64).contains(&xx) && (0..self.size as i64).contains(&yy);
                if inside {
                    let dist = dx.abs().max(dy.abs());
                    self.set(xx as usize, yy as usize, dist != 2 && dist != 4);
                }
            }
        }
    }

    fn alignment(&mut self, x: usize, y: usize) {
        for dy in -2i64..=2 {
            for dx in -2i64..=2 {
                self.set((x as i64 + dx) as usize, (y as i64 + dy) as usize, dx.abs().max(dy.abs()) != 1);
            }
        }
    }

    /// The 15 format bits (level and mask, BCH-coded) in both copies, and
    /// the dark module.
    fn format(&mut self, ecc: Ecc, mask: u8) {
        let data = (ecc.format_bits() << 3) | u32::from(mask);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let size = self.size;
        for i in 0..=5 {
            self.set(8, i, bit(bits, i));
        }
        self.set(8, 7, bit(bits, 6));
        self.set(8, 8, bit(bits, 7));
        self.set(7, 8, bit(bits, 8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(bits, i));
        }
        for i in 0..8 {
            self.set(size - 1 - i, 8, bit(bits, i));
        }
        for i in 8..15 {
            self.set(8, size - 15 + i, bit(bits, i));
        }
        self.set(8, size - 8, true);
    }

    /// The 18 version bits of a code of version 7 and up, in both copies.
    fn version_bits(&mut self) {
        if self.version < 7 {
            return;
        }
        let ver = self.version as u32;
        let mut rem = ver;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = (ver << 12) | rem;
        for i in 0..18 {
            let (a, b) = (self.size - 11 + i % 3, i / 3);
            self.set(a, b, bit(bits, i));
            self.set(b, a, bit(bits, i));
        }
    }

    /// The codewords in the two-column zigzag from the bottom right,
    /// skipping the function modules and the vertical timing column.
    fn codewords(&mut self, data: &[u8]) {
        let size = self.size;
        let mut i = 0;
        let mut right = size - 1;
        loop {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = right - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    let at = y * size + x;
                    if !self.function[at] && i < data.len() * 8 {
                        self.modules[at] = (data[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }
                }
            }
            if right < 2 {
                break;
            }
            right -= 2;
        }
    }

    /// Inverts the data modules `mask` selects (twice undoes it).
    fn apply(&mut self, mask: u8) {
        for y in 0..self.size {
            for x in 0..self.size {
                let i = y * self.size + x;
                if !self.function[i] && masked(mask, x, y) {
                    self.modules[i] = !self.modules[i];
                }
            }
        }
    }
}

/// The run lengths of one row or column, newest first, with the light
/// border counted at both ends.
struct Runs {
    size: i64,
    history: [i64; 7],
}

impl Runs {
    fn add(&mut self, mut run: i64) {
        if self.history[0] == 0 {
            run += self.size;
        }
        self.history.copy_within(0..6, 1);
        self.history[0] = run;
    }

    /// Finder-like 1:1:3:1:1 patterns with 4 light modules on a side.
    fn patterns(&self) -> i64 {
        let h = &self.history;
        let n = h[1];
        let core = n > 0 && h[2] == n && h[3] == n * 3 && h[4] == n && h[5] == n;
        i64::from(core && h[0] >= n * 4 && h[6] >= n) + i64::from(core && h[6] >= n * 4 && h[0] >= n)
    }

    fn end(&mut self, dark: bool, mut run: i64) -> i64 {
        if dark {
            self.add(run);
            run = 0;
        }
        run += self.size;
        self.add(run);
        self.patterns()
    }
}

/// The standard's penalty score of `modules` (lower is better).
pub(super) fn penalty(modules: &[bool], size: usize) -> i64 {
    let at = |x: usize, y: usize| modules[y * size + x];
    let mut score = 0;
    for horizontal in [true, false] {
        for a in 0..size {
            let mut runs = Runs { size: size as i64, history: [0; 7] };
            let (mut color, mut run) = (false, 0i64);
            for b in 0..size {
                let m = if horizontal { at(b, a) } else { at(a, b) };
                if m == color {
                    run += 1;
                    if run == 5 {
                        score += N1;
                    } else if run > 5 {
                        score += 1;
                    }
                } else {
                    runs.add(run);
                    if !color {
                        score += runs.patterns() * N3;
                    }
                    color = m;
                    run = 1;
                }
            }
            score += runs.end(color, run) * N3;
        }
    }
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = at(x, y);
            if c == at(x + 1, y) && c == at(x, y + 1) && c == at(x + 1, y + 1) {
                score += N2;
            }
        }
    }
    let dark = modules.iter().filter(|&&m| m).count() as i64;
    let total = (size * size) as i64;
    let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
    score + k * N4
}
