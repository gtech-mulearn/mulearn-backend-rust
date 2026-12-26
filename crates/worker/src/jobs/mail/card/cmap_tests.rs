//! Unit tests of [`super`]: format 4 and 12 lookups and the subtable choice. The subtable builders
//! are shared with the font tests.

use super::*;

/// A format 12 cmap subtable from (first code, last code, first glyph) groups.
pub fn format12_subtable(groups: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut out = vec![0, 12, 0, 0];
    out.extend((16 + 12 * groups.len() as u32).to_be_bytes());
    out.extend([0; 4]);
    out.extend((groups.len() as u32).to_be_bytes());
    for value in groups.iter().flat_map(|&(first, last, glyph)| [first, last, glyph]) {
        out.extend(value.to_be_bytes());
    }
    out
}

/// A format 4 subtable: 'A' maps to glyph 3 through the glyph array, 'B' to glyph 0 there.
pub fn format4_subtable() -> Vec<u8> {
    let words: [u16; 16] = [4, 32, 0, 4, 4, 1, 0, 0x42, 0xFFFF, 0, 0x41, 0xFFFF, 0, 1, 4, 0];
    words.iter().chain(&[3, 0]).flat_map(|w| w.to_be_bytes()).collect()
}

/// A cmap table with one (platform, encoding) record per subtable, in order.
fn cmap_table(subtables: &[(u16, u16, &[u8])]) -> Vec<u8> {
    let mut table = vec![0, 0];
    table.extend((subtables.len() as u16).to_be_bytes());
    let mut offset = 4 + 8 * subtables.len();
    for &(platform, encoding, subtable) in subtables {
        table.extend(platform.to_be_bytes());
        table.extend(encoding.to_be_bytes());
        table.extend((offset as u32).to_be_bytes());
        offset += subtable.len();
    }
    for &(_, _, subtable) in subtables {
        table.extend(subtable);
    }
    table
}

#[test]
fn format_4_maps_through_deltas_and_the_glyph_array() {
    let subtable = format4_subtable();
    let found: Vec<Option<u16>> =
        [0x40, 0x41, 0x42, 0x43, 0xFFFF].iter().map(|&code| format4(&subtable, code)).collect();
    assert_eq!(found, [None, Some(3), None, None, Some(0)], "0xFFFF wraps to glyph 0 through its delta");
    assert_eq!(format4(&subtable, 0x1_0000), None, "beyond the Basic Multilingual Plane");
    assert_eq!(format4(&subtable[..20], 0x41), None, "truncated subtable");
}

#[test]
fn format_12_maps_whole_groups() {
    let subtable = format12_subtable(&[(0x41, 0x42, 1), (0x1F680, 0x1F680, 2), (0x2_0000, 0x2_FFFF, 0xFFF0)]);
    let found: Vec<Option<u16>> =
        [0x30, 0x41, 0x42, 0x43, 0x1F680, 0x2_0005, 0x2_0010].iter().map(|&code| format12(&subtable, code)).collect();
    assert_eq!(found, [None, Some(1), Some(2), None, Some(2), Some(0xFFF5), None], "glyph ids past 0xFFFF are none");
    assert_eq!(format12(&subtable[..20], 0x41), None, "truncated subtable");
}

#[test]
fn find_prefers_unicode_format_12_then_format_4() {
    let (four, twelve) = (format4_subtable(), format12_subtable(&[(0x41, 0x41, 7)]));
    let both = cmap_table(&[(3, 1, &four), (3, 10, &twelve)]);
    assert_eq!(Cmap::find(&both).lookup(0x41), Some(7));
    let unicode_platform = cmap_table(&[(1, 0, &twelve), (0, 3, &four)]);
    assert!(matches!(Cmap::find(&unicode_platform), Cmap::Segments(_)), "Mac Roman (1, 0) is skipped");
    assert_eq!(Cmap::find(&unicode_platform).lookup(0x41), Some(3));
    assert!(matches!(Cmap::find(&cmap_table(&[(3, 0, &four)])), Cmap::Missing), "(3, 0) is the symbol encoding");
    assert!(matches!(Cmap::find(&[0, 0, 0, 9]), Cmap::Missing), "records cut off");
    let mut bad_offset = cmap_table(&[(3, 1, &four)]);
    bad_offset[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(matches!(Cmap::find(&bad_offset), Cmap::Missing));
    assert_eq!(Cmap::Missing.lookup(0x41), None);
}
