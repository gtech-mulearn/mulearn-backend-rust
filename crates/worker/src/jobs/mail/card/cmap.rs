//! Character-to-glyph lookup through the font's cmap table.
//!
//! Ports the character mapping behind `utils/karma_voucher.py:generate_karma_voucher`: Pillow
//! 10.1.0's basic layout asks FreeType (`FT_Get_Char_Index`) for each character's glyph, on the
//! Unicode charmap FreeType selects when it opens the font: a format 12 subtable when there is
//! one, else format 4. Roboto-Light has only format 4.

use super::font::{u16_at, u32_at};

/// The Unicode cmap subtable in use.
#[derive(Debug, Clone, Copy)]
pub enum Cmap<'a> {
    /// Format 4: segments over the Basic Multilingual Plane.
    Segments(&'a [u8]),
    /// Format 12: groups over all of Unicode.
    Groups(&'a [u8]),
    /// No Unicode subtable: every character is .notdef.
    Missing,
}

impl<'a> Cmap<'a> {
    /// Picks the subtable FreeType would from a cmap table: a Unicode format 12 one first, else a
    /// Unicode format 4 one.
    pub fn find(cmap: &'a [u8]) -> Self {
        let mut found = Cmap::Missing;
        for record in 0..usize::from(u16_at(cmap, 2).unwrap_or(0)) {
            let at = 4 + 8 * record;
            let (Some(platform), Some(encoding), Some(offset)) =
                (u16_at(cmap, at), u16_at(cmap, at + 2), u32_at(cmap, at + 4))
            else {
                break;
            };
            let Some(subtable) = cmap.get(offset as usize..) else { continue };
            if platform == 0 || (platform == 3 && matches!(encoding, 1 | 10)) {
                match u16_at(subtable, 0) {
                    Some(12) => return Cmap::Groups(subtable),
                    Some(4) => found = Cmap::Segments(subtable),
                    _ => {}
                }
            }
        }
        found
    }

    /// The glyph `code` maps to; `None` when the subtable has none.
    pub fn lookup(&self, code: u32) -> Option<u16> {
        match *self {
            Cmap::Segments(subtable) => format4(subtable, code),
            Cmap::Groups(subtable) => format12(subtable, code),
            Cmap::Missing => None,
        }
    }
}

/// Looks `code` up in a format 4 subtable (binary search over the segment end codes).
fn format4(subtable: &[u8], code: u32) -> Option<u16> {
    let code = u16::try_from(code).ok()?;
    let segments = usize::from(u16_at(subtable, 6)? / 2);
    let (ends, starts, deltas, ranges) = (14, 16 + 2 * segments, 16 + 4 * segments, 16 + 6 * segments);
    let (mut low, mut high) = (0, segments);
    while low < high {
        let mid = usize::midpoint(low, high);
        if u16_at(subtable, ends + 2 * mid)? < code { low = mid + 1 } else { high = mid }
    }
    if low == segments || code < u16_at(subtable, starts + 2 * low)? {
        return None;
    }
    let delta = u16_at(subtable, deltas + 2 * low)?;
    let range = usize::from(u16_at(subtable, ranges + 2 * low)?);
    if range == 0 {
        return Some(code.wrapping_add(delta));
    }
    let start = u16_at(subtable, starts + 2 * low)?;
    let glyph = u16_at(subtable, ranges + 2 * low + range + 2 * usize::from(code - start))?;
    (glyph != 0).then(|| glyph.wrapping_add(delta))
}

/// Looks `code` up in a format 12 subtable (binary search over the groups).
fn format12(subtable: &[u8], code: u32) -> Option<u16> {
    let groups = u32_at(subtable, 12)? as usize;
    let (mut low, mut high) = (0, groups);
    while low < high {
        let mid = usize::midpoint(low, high);
        if u32_at(subtable, 16 + 12 * mid + 4)? < code { low = mid + 1 } else { high = mid }
    }
    let group = 16 + 12 * low;
    if low == groups || code < u32_at(subtable, group)? {
        return None;
    }
    u16::try_from(u32_at(subtable, group + 8)?.checked_add(code - u32_at(subtable, group)?)?).ok()
}

#[cfg(test)]
#[path = "cmap_tests.rs"]
pub(super) mod tests;
