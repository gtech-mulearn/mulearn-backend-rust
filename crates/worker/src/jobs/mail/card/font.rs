//! A minimal TrueType reader: just enough of Roboto-Light to lay out and outline the card text.
//!
//! Ports the font half of `utils/karma_voucher.py:generate_karma_voucher`. Pillow 10.1.0's
//! `ImageFont.truetype(path, size)` opens the font with FreeType at `size` pixels per em, and its
//! basic layout (the one production uses: its image has no FriBiDi, so no Raqm) maps each character
//! through the cmap, with no shaping and no kerning (Roboto-Light has no legacy `kern` table, the
//! only one basic layout reads). A character the font lacks gets glyph 0 (.notdef).
//!
//! Reads head, hhea, maxp, hmtx, loca (short and long) and glyf (simple and composite glyphs with
//! their transforms); [`super::cmap`] reads the cmap. Sizes use FreeType's 16.16 fixed-point
//! scale, and advances and the ascender are rounded to whole pixels the way FreeType rounds its
//! hinted metrics, so the pen lands where Pillow's does. Outlines are not hinted (there is no bytecode
//! interpreter here): FreeType's v40 hinter snaps horizontal edges to the pixel grid, so edges here
//! can sit up to half a pixel off and come out softer.

use super::cmap::Cmap;

/// Deepest composite nesting followed; deeper (or cyclic) references are left out.
const MAX_COMPONENT_DEPTH: u8 = 8;

/// One outline point in pixels, y up, relative to the glyph origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// Pixels right of the origin.
    pub x: f32,
    /// Pixels above the baseline.
    pub y: f32,
    /// Whether the point is on the curve (else it is a quadratic control point).
    pub on_curve: bool,
}

/// A closed contour of TrueType quadratic points.
pub type Contour = Vec<Point>;

/// The tables of a parsed font, borrowed from its bytes.
#[derive(Debug, Clone, Copy)]
pub struct Font<'a> {
    loca: &'a [u8],
    glyf: &'a [u8],
    hmtx: &'a [u8],
    cmap: Cmap<'a>,
    units_per_em: u16,
    ascender: i16,
    x_min: i16,
    y_min: i16,
    y_max: i16,
    long_loca: bool,
    num_glyphs: u16,
    num_h_metrics: u16,
}

/// A font at one pixel size: FreeType's scale and its rounded metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    /// FreeType's 16.16 scale: 26.6 pixels per font unit, `FT_DivFix(ppem << 6, units_per_em)`.
    fixed: i64,
    /// The same scale as pixels per font unit.
    pub scale: f32,
    /// The ascender in whole pixels: Pillow's anchor "a" sits this far above the baseline.
    pub ascender: i32,
    /// Leftmost ink of any glyph relative to its origin, in whole pixels (floor).
    pub left: i32,
    /// Highest ink of any glyph above the baseline, in whole pixels (ceil, plus a pixel of slack).
    pub top: i32,
    /// Lowest ink of any glyph below the baseline, in whole pixels (ceil, plus a pixel of slack).
    pub bottom: i32,
}

/// Where a glyph's points go: `[a, b, c, d]` maps (x, y) to (a·x + c·y, b·x + d·y), then
/// (`dx`, `dy`) in pixels is added.
#[derive(Debug, Clone, Copy)]
struct Placement {
    matrix: [f32; 4],
    dx: f32,
    dy: f32,
}

impl<'a> Font<'a> {
    /// Reads the tables the card needs; `None` when one is missing or malformed.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        let head = table(data, *b"head")?;
        let hhea = table(data, *b"hhea")?;
        let maxp = table(data, *b"maxp")?;
        Some(Font {
            loca: table(data, *b"loca")?,
            glyf: table(data, *b"glyf")?,
            hmtx: table(data, *b"hmtx")?,
            cmap: table(data, *b"cmap").map_or(Cmap::Missing, Cmap::find),
            units_per_em: u16_at(head, 18).filter(|&units| units > 0)?,
            x_min: i16_at(head, 36)?,
            y_min: i16_at(head, 38)?,
            y_max: i16_at(head, 42)?,
            long_loca: i16_at(head, 50)? == 1,
            ascender: i16_at(hhea, 4)?,
            num_h_metrics: u16_at(hhea, 34).filter(|&count| count > 0)?,
            num_glyphs: u16_at(maxp, 4)?,
        })
    }

    /// FreeType's scale and rounded metrics at `ppem` pixels per em.
    pub fn size(&self, ppem: u16) -> Size {
        let fixed = div_fix(i64::from(ppem) << 6, i64::from(self.units_per_em));
        let scale = fixed as f32 / 4_194_304.0; // 2^16 (16.16) × 2^6 (26.6)
        let pixels = |units: i16| f32::from(units) * scale;
        Size {
            fixed,
            scale,
            ascender: pix_round(mul_fix(i64::from(self.ascender), fixed)),
            left: pixels(self.x_min).floor() as i32,
            top: pixels(self.y_max).ceil() as i32 + 1,
            bottom: (-pixels(self.y_min)).ceil() as i32 + 1,
        }
    }

    /// The glyph for `ch`: 0 (.notdef) when the font lacks it.
    pub fn glyph_index(&self, ch: char) -> u16 {
        self.cmap.lookup(u32::from(ch)).filter(|&glyph| glyph < self.num_glyphs).unwrap_or(0)
    }

    /// The advance width in font units (glyphs past the last long metric share its width).
    pub fn advance_units(&self, glyph: u16) -> u16 {
        u16_at(self.hmtx, 4 * usize::from(glyph.min(self.num_h_metrics - 1))).unwrap_or(0)
    }

    /// The advance in whole pixels, as FreeType's hinted load rounds it:
    /// `FT_PIX_ROUND(FT_MulFix(advance, scale))`.
    pub fn advance(&self, glyph: u16, size: &Size) -> i32 {
        pix_round(mul_fix(i64::from(self.advance_units(glyph)), size.fixed))
    }

    /// The left side bearing in font units, from hmtx.
    fn left_side_bearing(&self, glyph: u16) -> i16 {
        let (glyph, count) = (usize::from(glyph), usize::from(self.num_h_metrics));
        let offset = if glyph < count { 4 * glyph + 2 } else { 4 * count + 2 * (glyph - count) };
        i16_at(self.hmtx, offset).unwrap_or(0)
    }

    /// The glyph's contours in pixels at `size`, y up, origin at the pen. Like FreeType, the
    /// outline is shifted so its left edge sits at the hmtx left side bearing.
    pub fn outline(&self, glyph: u16, size: &Size) -> Vec<Contour> {
        let shift = self
            .glyph_data(glyph)
            .and_then(|data| i16_at(data, 2))
            .map_or(0.0, |x_min| (f32::from(self.left_side_bearing(glyph)) - f32::from(x_min)) * size.scale);
        let mut contours = Vec::new();
        let place = Placement { matrix: [1.0, 0.0, 0.0, 1.0], dx: shift, dy: 0.0 };
        self.collect(glyph, place, size.scale, 0, &mut contours);
        contours
    }

    /// The glyf bytes of `glyph`; `None` for an empty glyph or a bad loca entry.
    fn glyph_data(&self, glyph: u16) -> Option<&'a [u8]> {
        let index = usize::from(glyph);
        let (start, end) = if self.long_loca {
            (u32_at(self.loca, 4 * index)? as usize, u32_at(self.loca, 4 * index + 4)? as usize)
        } else {
            (2 * usize::from(u16_at(self.loca, 2 * index)?), 2 * usize::from(u16_at(self.loca, 2 * index + 2)?))
        };
        if start >= end { None } else { self.glyf.get(start..end) }
    }

    /// Appends `glyph`'s contours, scaled by `scale` and placed by `place`, to `out`.
    fn collect(&self, glyph: u16, place: Placement, scale: f32, depth: u8, out: &mut Vec<Contour>) {
        let Some(data) = self.glyph_data(glyph) else { return };
        match i16_at(data, 0) {
            Some(count @ 0..) => {
                let contours = simple_glyph(data, count as usize).unwrap_or_default();
                out.extend(contours.into_iter().map(|contour| {
                    let point = |(x, y, on_curve)| {
                        let (x, y) = place.apply(f32::from(x) * scale, f32::from(y) * scale);
                        Point { x, y, on_curve }
                    };
                    contour.into_iter().map(point).collect()
                }));
            }
            Some(_) if depth < MAX_COMPONENT_DEPTH => self.composite(data, place, scale, depth, out),
            _ => {}
        }
    }

    /// Appends a composite glyph's components. Offsets are unscaled unless the component asks
    /// otherwise; with ROUND_XY_TO_GRID the vertical offset is rounded to a whole pixel, as
    /// FreeType's v40 hinted loader does (it leaves the horizontal one alone). A point-matched
    /// component is moved so its point `arg2` meets point `arg1` of the components before it.
    fn composite(&self, data: &[u8], place: Placement, scale: f32, depth: u8, out: &mut Vec<Contour>) {
        let first = out.len();
        let mut reader = Reader { data, pos: 10 };
        loop {
            let (Some(flags), Some(child)) = (reader.u16(), reader.u16()) else { return };
            let (words, xy_values) = (flags & 0x0001 != 0, flags & 0x0002 != 0);
            let mut arg = || match (words, xy_values) {
                (true, true) => reader.u16().map(|word| i32::from(word as i16)),
                (true, false) => reader.u16().map(i32::from),
                (false, true) => reader.u8().map(|byte| i32::from(byte as i8)),
                (false, false) => reader.u8().map(i32::from),
            };
            let (Some(arg1), Some(arg2)) = (arg(), arg()) else { return };
            let Some(matrix) = component_matrix(&mut reader, flags) else { return };
            let (mut dx, mut dy) = if xy_values { (arg1 as f32, arg2 as f32) } else { (0.0, 0.0) };
            if flags & 0x0800 != 0 && flags & 0x1000 == 0 {
                (dx, dy) = (matrix[0] * dx + matrix[2] * dy, matrix[1] * dx + matrix[3] * dy);
            }
            (dx, dy) = (dx * scale, dy * scale);
            if flags & 0x0004 != 0 {
                dy = (dy + 0.5).floor();
            }
            let start = out.len();
            let (dx, dy) = place.apply(dx, dy);
            let m = place.matrix;
            let child_matrix = [
                m[0] * matrix[0] + m[2] * matrix[1],
                m[1] * matrix[0] + m[3] * matrix[1],
                m[0] * matrix[2] + m[2] * matrix[3],
                m[1] * matrix[2] + m[3] * matrix[3],
            ];
            self.collect(child, Placement { matrix: child_matrix, dx, dy }, scale, depth + 1, out);
            if !xy_values {
                let (before, added) = out[first..].split_at_mut(start - first);
                if let (Some(target), Some(moved)) = (nth_point(before, arg1), nth_point(added, arg2)) {
                    let (shift_x, shift_y) = (target.x - moved.x, target.y - moved.y);
                    for point in added.iter_mut().flatten() {
                        (point.x, point.y) = (point.x + shift_x, point.y + shift_y);
                    }
                }
            }
            if flags & 0x0020 == 0 {
                return;
            }
        }
    }
}

impl Placement {
    /// Maps a point in pixels (before placement) to its placed position.
    fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let [xx, yx, xy, yy] = self.matrix;
        (xx * x + xy * y + self.dx, yx * x + yy * y + self.dy)
    }
}

/// A component's 2×2 transform `[a, b, c, d]`: a uniform scale, separate x and y scales, a full
/// matrix, or the identity, as its flags say.
fn component_matrix(reader: &mut Reader<'_>, flags: u16) -> Option<[f32; 4]> {
    if flags & 0x0008 != 0 {
        let scale = reader.f2dot14()?;
        Some([scale, 0.0, 0.0, scale])
    } else if flags & 0x0040 != 0 {
        let (x, y) = (reader.f2dot14()?, reader.f2dot14()?);
        Some([x, 0.0, 0.0, y])
    } else if flags & 0x0080 != 0 {
        Some([reader.f2dot14()?, reader.f2dot14()?, reader.f2dot14()?, reader.f2dot14()?])
    } else {
        Some([1.0, 0.0, 0.0, 1.0])
    }
}

/// The `index`-th point across `contours`, counting from 0.
fn nth_point(contours: &[Contour], index: i32) -> Option<Point> {
    contours.iter().flatten().nth(usize::try_from(index).ok()?).copied()
}

/// A simple glyph's contours as (x, y, on-curve) in font units; `None` if malformed.
fn simple_glyph(data: &[u8], contour_count: usize) -> Option<Vec<Vec<(i16, i16, bool)>>> {
    let mut reader = Reader { data, pos: 10 };
    let ends: Vec<usize> = (0..contour_count).map(|_| reader.u16().map(usize::from)).collect::<Option<_>>()?;
    let point_count = ends.last().map_or(0, |&end| end + 1);
    let instructions = usize::from(reader.u16()?);
    reader.pos += instructions;
    let mut flags = Vec::with_capacity(point_count);
    while flags.len() < point_count {
        let flag = reader.u8()?;
        let repeat = if flag & 0x08 != 0 { reader.u8()? } else { 0 };
        flags.extend(std::iter::repeat_n(flag, 1 + usize::from(repeat)));
    }
    flags.truncate(point_count);
    let xs = coordinates(&mut reader, &flags, 0x02, 0x10)?;
    let ys = coordinates(&mut reader, &flags, 0x04, 0x20)?;
    let mut start = 0;
    ends.iter()
        .map(|&end| {
            let contour = (start..=end)
                .map(|i| Some((*xs.get(i)?, *ys.get(i)?, flags.get(i)? & 0x01 != 0)))
                .collect::<Option<Vec<_>>>();
            start = end + 1;
            contour
        })
        .collect()
}

/// Decodes one axis of a simple glyph's delta-encoded coordinates.
fn coordinates(reader: &mut Reader<'_>, flags: &[u8], short: u8, same_or_positive: u8) -> Option<Vec<i16>> {
    let mut value = 0i16;
    flags
        .iter()
        .map(|&flag| {
            let delta = match (flag & short != 0, flag & same_or_positive != 0) {
                (true, true) => i16::from(reader.u8()?),
                (true, false) => -i16::from(reader.u8()?),
                (false, true) => 0,
                (false, false) => reader.u16()? as i16,
            };
            value = value.wrapping_add(delta);
            Some(value)
        })
        .collect()
}

/// The bytes of table `tag`, from the table directory.
fn table(data: &[u8], tag: [u8; 4]) -> Option<&[u8]> {
    let count = usize::from(u16_at(data, 4)?);
    let record = (0..count).map(|i| 12 + 16 * i).find(|&at| data.get(at..at + 4) == Some(&tag[..]))?;
    let (offset, length) = (u32_at(data, record + 8)? as usize, u32_at(data, record + 12)? as usize);
    data.get(offset..offset.checked_add(length)?)
}

/// FreeType's `FT_MulFix`: `a × b / 2^16`, rounded half away from zero.
fn mul_fix(a: i64, b: i64) -> i64 {
    let product = (a.abs() * b.abs() + 0x8000) >> 16;
    if (a < 0) == (b < 0) { product } else { -product }
}

/// FreeType's `FT_DivFix` for non-negative operands: `a × 2^16 / b`, rounded half up.
fn div_fix(a: i64, b: i64) -> i64 {
    ((a << 16) + b / 2) / b
}

/// FreeType's `FT_PIX_ROUND` of a 26.6 value, in whole pixels (half rounds up).
fn pix_round(value: i64) -> i32 {
    (value + 32).div_euclid(64) as i32
}

/// A big-endian `u16` at `offset`.
pub(super) fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(offset..offset + 2)?.try_into().ok()?))
}

/// A big-endian `i16` at `offset`.
fn i16_at(data: &[u8], offset: usize) -> Option<i16> {
    u16_at(data, offset).map(|value| value as i16)
}

/// A big-endian `u32` at `offset`.
pub(super) fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(offset..offset + 4)?.try_into().ok()?))
}

/// A cursor over big-endian font data.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    /// The next byte.
    fn u8(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    /// The next big-endian `u16`.
    fn u16(&mut self) -> Option<u16> {
        let value = u16_at(self.data, self.pos)?;
        self.pos += 2;
        Some(value)
    }

    /// The next F2Dot14 fixed-point number.
    fn f2dot14(&mut self) -> Option<f32> {
        self.u16().map(|raw| f32::from(raw as i16) / 16384.0)
    }
}

#[cfg(test)]
#[path = "font_tests.rs"]
mod tests;
