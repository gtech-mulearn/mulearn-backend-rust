//! Unit tests of [`super`] on the embedded Roboto-Light (advances and metrics as Pillow reports
//! them, known outlines, composites) and on small fonts built here (format 12, long loca, every
//! composite transform, malformed data).

use super::super::cmap::tests::{format4_subtable, format12_subtable};
use super::*;

/// The card's font, as embedded by the parent module.
fn roboto() -> Font<'static> {
    Font::parse(super::super::FONT_BYTES).unwrap()
}

/// The points of `contour` as (x, y, on-curve), for comparisons.
fn points(contour: &Contour) -> Vec<(f32, f32, bool)> {
    contour.iter().map(|p| (p.x, p.y, p.on_curve)).collect()
}

/// Asserts two lengths in pixels agree to within float noise.
fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-3, "{actual} != {expected}");
}

/// A simple glyph with every coordinate stored as a 16-bit delta and every point on the curve.
fn simple(contours: &[&[(i16, i16)]]) -> Vec<u8> {
    let all: Vec<(i16, i16)> = contours.iter().flat_map(|c| c.iter().copied()).collect();
    let mut out = (contours.len() as i16).to_be_bytes().to_vec();
    let x_min = all.iter().map(|p| p.0).min().unwrap_or(0);
    out.extend(x_min.to_be_bytes());
    out.extend([0; 6]); // the rest of the bounding box is not read
    let mut end = 0;
    for contour in contours {
        end += contour.len();
        out.extend((end as u16 - 1).to_be_bytes());
    }
    out.extend([0, 0]); // no instructions
    out.extend(std::iter::repeat_n(0x01, all.len()));
    let (mut xs, mut ys, mut previous) = (Vec::new(), Vec::new(), (0, 0));
    for &(x, y) in &all {
        xs.extend((x - previous.0).to_be_bytes());
        ys.extend((y - previous.1).to_be_bytes());
        previous = (x, y);
    }
    out.extend(xs);
    out.extend(ys);
    out
}

/// A composite glyph: (flags, glyph, arg1, arg2, F2Dot14 transform values) per component;
/// ARG_1_AND_2_ARE_WORDS and MORE_COMPONENTS are added here.
fn composite(components: &[(u16, u16, i16, i16, &[i16])]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0];
    for (i, &(flags, glyph, arg1, arg2, transform)) in components.iter().enumerate() {
        let more = if i + 1 < components.len() { 0x0020 } else { 0 };
        out.extend((flags | 0x0001 | more).to_be_bytes());
        out.extend(glyph.to_be_bytes());
        out.extend(arg1.to_be_bytes());
        out.extend(arg2.to_be_bytes());
        for value in transform {
            out.extend(value.to_be_bytes());
        }
    }
    out
}

/// A 1000-unit font of `glyphs` (each with advance 500 + 10·index and lsb = its x_min, except that
/// only the first `long_metrics` get a long hmtx entry) and one (3, encoding) cmap subtable.
fn build(glyphs: &[Vec<u8>], long_metrics: usize, encoding: u16, subtable: &[u8], long_loca: bool) -> Vec<u8> {
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    for (at, value) in [(36, -100i16), (38, -200), (40, 1000), (42, 900), (50, i16::from(long_loca))] {
        head[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }
    let mut hhea = vec![0; 36];
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[34..36].copy_from_slice(&(long_metrics as u16).to_be_bytes());
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend((glyphs.len() as u16).to_be_bytes());
    let (mut hmtx, mut loca, mut glyf) = (Vec::new(), Vec::new(), Vec::new());
    for (index, glyph) in glyphs.iter().enumerate() {
        let lsb = glyph.get(2..4).map_or([0, 0], |b| [b[0], b[1]]);
        if index < long_metrics {
            hmtx.extend((500 + 10 * index as u16).to_be_bytes());
        }
        hmtx.extend(lsb);
        let offset = glyf.len() as u32;
        loca.extend(if long_loca {
            offset.to_be_bytes().to_vec()
        } else {
            ((offset / 2) as u16).to_be_bytes().to_vec()
        });
        glyf.extend(glyph);
        glyf.resize(glyf.len().next_multiple_of(2), 0);
    }
    let end = glyf.len() as u32;
    loca.extend(if long_loca { end.to_be_bytes().to_vec() } else { ((end / 2) as u16).to_be_bytes().to_vec() });
    let mut cmap = vec![0, 0, 0, 1, 0, 3];
    cmap.extend(encoding.to_be_bytes());
    cmap.extend(12u32.to_be_bytes());
    cmap.extend(subtable);
    let tables: [(&[u8; 4], Vec<u8>); 7] = [
        (b"head", head),
        (b"hhea", hhea),
        (b"maxp", maxp),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"glyf", glyf),
        (b"cmap", cmap),
    ];
    let mut font = vec![0, 1, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0];
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        font.extend(*tag);
        font.extend([0; 4]);
        font.extend((offset as u32).to_be_bytes());
        font.extend((data.len() as u32).to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        font.extend(data);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    font
}

/// Glyph 1 of the synthetic fonts: a 100-unit square at the origin.
const SQUARE: &[(i16, i16)] = &[(0, 0), (100, 0), (100, 100), (0, 100)];

#[test]
fn parses_the_embedded_font() {
    let font = roboto();
    assert_eq!((font.units_per_em, font.ascender, font.num_glyphs, font.num_h_metrics), (2048, 1900, 1004, 1004));
    assert_eq!((font.x_min, font.y_min, font.y_max, font.long_loca), (-1504, -555, 2163, false));
    assert!(matches!(font.cmap, Cmap::Segments(_)), "Roboto-Light has only format 4 subtables");
}

#[test]
fn maps_characters_through_the_format_4_cmap() {
    let font = roboto();
    let cases = [('A', 37), (' ', 4), ('\0', 1), ('\r', 3), ('Á', 499), ('é', 534), ('\u{301}', 169)];
    for (ch, glyph) in cases {
        assert_eq!(font.glyph_index(ch), glyph, "{ch:?}");
    }
    for missing in ['\n', '\t', 'അ', '🚀', '\u{FFFF}', '\u{10FFFF}'] {
        assert_eq!(font.glyph_index(missing), 0, "{missing:?} falls back to .notdef");
    }
}

#[test]
fn advances_round_like_freetype_and_match_pillow() {
    let font = roboto();
    let pillow: [(u16, [i32; 10]); 4] = [
        (20, [12, 10, 11, 11, 17, 10, 11, 11, 11, 12]),
        (30, [19, 15, 16, 16, 26, 16, 16, 17, 16, 17]),
        (45, [28, 23, 25, 24, 39, 23, 25, 25, 25, 26]),
        (60, [37, 30, 33, 32, 52, 31, 33, 34, 33, 35]),
    ];
    for (ppem, expected) in pillow {
        let size = font.size(ppem);
        let advances: Vec<i32> = "AshaMenon#".chars().map(|ch| font.advance(font.glyph_index(ch), &size)).collect();
        assert_eq!(advances, expected, "{ppem} px (Pillow's getlength per character)");
    }
    // Scaled advances just under .5 px that FreeType's 26.6 rounding pushes up, as Pillow shows.
    for (ppem, ch, expected) in [(20, '¼', 15), (30, 'e', 16), (45, '¢', 25), (60, 'ł', 16), (60, '₽', 39)] {
        assert_eq!(font.advance(font.glyph_index(ch), &font.size(ppem)), expected, "{ch} at {ppem} px");
    }
    assert_eq!(font.advance_units(37), 1279);
}

#[test]
fn sizes_carry_freetypes_scale_and_rounded_metrics() {
    let font = roboto();
    let ascenders: Vec<i32> = [20, 30, 45, 60].iter().map(|&ppem| font.size(ppem).ascender).collect();
    assert_eq!(ascenders, [19, 28, 42, 56], "Pillow's getmetrics()[0]");
    let size = font.size(60);
    assert_eq!(size.fixed, 122_880);
    close(size.scale, 60.0 / 2048.0);
    assert_eq!((size.left, size.top, size.bottom), (-45, 65, 18));
}

#[test]
fn fixed_point_helpers_match_freetype() {
    assert_eq!(div_fix(60 << 6, 2048), 122_880);
    assert_eq!(div_fix(10 << 6, 1000), 41_943);
    assert_eq!(mul_fix(1279, 122_880), 2398);
    assert_eq!(mul_fix(-3, 0x8000), -2, "half rounds away from zero");
    assert_eq!(mul_fix(3, -0x8000), -2);
    assert_eq!(mul_fix(-4, -0x8000), 2);
    assert_eq!([pix_round(2398), pix_round(32), pix_round(31), pix_round(-32), pix_round(-33)], [37, 1, 0, 0, -1]);
}

#[test]
fn outlines_simple_glyphs() {
    let font = roboto();
    let size = font.size(60);
    let s = size.scale;
    let outline = font.outline(font.glyph_index('I'), &size);
    assert_eq!(outline.len(), 1);
    let expected =
        [(334.0 * s, 0.0, true), (211.0 * s, 0.0, true), (211.0 * s, 1456.0 * s, true), (334.0 * s, 1456.0 * s, true)];
    for (actual, expected) in points(&outline[0]).into_iter().zip(expected) {
        close(actual.0, expected.0);
        close(actual.1, expected.1);
        assert_eq!(actual.2, expected.2);
    }
    let o = font.outline(font.glyph_index('o'), &size);
    assert_eq!(o.iter().map(Vec::len).collect::<Vec<_>>(), [16, 15]);
    assert!(o.iter().flatten().any(|p| !p.on_curve), "curves have control points");
    assert_eq!(font.outline(font.glyph_index(' '), &size).len(), 0);
    assert_eq!(font.outline(0, &size).len(), 5, ".notdef is a box with four bars");
}

#[test]
fn outlines_composite_glyphs() {
    let font = roboto();
    let size = font.size(60);
    let a_acute = font.outline(font.glyph_index('Á'), &size);
    let a = font.outline(font.glyph_index('A'), &size);
    let acute = font.outline(117, &size);
    assert_eq!(a_acute.len(), 3);
    assert_eq!(a_acute[..2], a[..]);
    // The acute is offset by (447, 315) units; ROUND_XY_TO_GRID rounds only the vertical part.
    let (dx, dy) = (447.0 * size.scale, (315.0 * size.scale + 0.5).floor());
    assert_eq!(dy, 9.0);
    for (moved, original) in a_acute[2].iter().zip(&acute[0]) {
        close(moved.x, original.x + dx);
        close(moved.y, original.y + dy);
    }
}

#[test]
fn shifts_outlines_to_the_left_side_bearing() {
    let font = roboto();
    let size = font.size(60);
    // Glyph 386 has x_min 126 but lsb 125: FreeType draws it one unit further left.
    let left = font.outline(386, &size).iter().flatten().map(|p| p.x).fold(f32::MAX, f32::min);
    close(left, 125.0 * size.scale);
    assert_eq!(font.left_side_bearing(386), 125);
}

#[test]
fn reads_format_12_cmaps_long_loca_and_short_hmtx() {
    let cmap = format12_subtable(&[(0x41, 0x42, 1), (0x1F680, 0x1F680, 2)]);
    let glyphs = [Vec::new(), simple(&[SQUARE]), simple(&[&[(-50, 0), (0, 0), (0, 50)]])];
    let data = build(&glyphs, 2, 10, &cmap, true);
    let font = Font::parse(&data).unwrap();
    assert!(matches!(font.cmap, Cmap::Groups(_)));
    let mapped: Vec<u16> = ['A', 'B', 'C', '🚀', '\u{1F681}'].iter().map(|&ch| font.glyph_index(ch)).collect();
    assert_eq!(mapped, [1, 2, 0, 2, 0]);
    let size = font.size(1000);
    close(size.scale, 1.0);
    assert_eq!([font.advance(1, &size), font.advance(2, &size)], [510, 510], "glyph 2 reuses the last width");
    assert_eq!(font.left_side_bearing(2), -50);
    assert_eq!(
        points(&font.outline(1, &size)[0]),
        [(0.0, 0.0, true), (100.0, 0.0, true), (100.0, 100.0, true), (0.0, 100.0, true)]
    );
    assert_eq!(font.outline(2, &size)[0][0].x, -50.0);
    assert_eq!(font.outline(0, &size).len(), 0);
}

#[test]
fn composites_apply_scales_matrices_offsets_and_point_matching() {
    let f2 = |value: f32| (value * 16384.0) as i16;
    let glyphs = [
        Vec::new(),
        simple(&[SQUARE]),
        composite(&[(0x0002 | 0x0008, 1, 200, 50, &[f2(0.5)])]),
        composite(&[(0x0002 | 0x0040, 1, 0, 0, &[f2(1.5), f2(0.5)])]),
        composite(&[(0x0002 | 0x0080, 1, 0, 0, &[0, f2(1.0), f2(-1.0), 0])]),
        composite(&[(0x0002, 1, 0, 0, &[]), (0, 1, 2, 0, &[])]),
        composite(&[(0x0002 | 0x0008 | 0x0800, 1, 200, 100, &[f2(0.5)])]),
        composite(&[(0x0002 | 0x0004, 1, 33, 53, &[])]),
        composite(&[(0x0002, 2, 10, 0, &[])]),
    ];
    let data = build(&glyphs, glyphs.len(), 1, &format4_subtable(), false);
    let font = Font::parse(&data).unwrap();
    let size = font.size(1000);
    let corner = |glyph: u16, contour: usize| points(&font.outline(glyph, &size)[contour])[2];
    assert_eq!(corner(2, 0), (250.0, 100.0, true), "scale 0.5, unscaled offset");
    assert_eq!(corner(3, 0), (150.0, 50.0, true), "x and y scales");
    assert_eq!(corner(4, 0), (-100.0, 100.0, true), "a quarter turn: (x, y) to (-y, x)");
    assert_eq!(corner(5, 1), (200.0, 200.0, true), "point 0 of the second square meets point 2 of the first");
    assert_eq!(corner(6, 0), (150.0, 100.0, true), "SCALED_COMPONENT_OFFSET scales the offset too");
    assert_eq!(corner(8, 0), (260.0, 100.0, true), "nested composites add their offsets");
    let small = font.size(10);
    let rounded = points(&font.outline(7, &small)[0])[0];
    close(rounded.0, 33.0 * small.scale);
    assert_eq!(rounded.1, 1.0, "ROUND_XY_TO_GRID rounds 0.53 px up to a whole pixel");
}

#[test]
fn bad_fonts_and_glyphs_never_panic() {
    assert!(Font::parse(&[]).is_none());
    assert!(Font::parse(&[0, 1, 0, 0, 0, 200]).is_none());
    assert!(table(&[0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, b'h', b'e', b'a', b'd'], *b"head").is_none());
    let looping = composite(&[(0x0002, 1, 1, 0, &[])]);
    let truncated = vec![0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3];
    let bad_component = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x08, 0, 1, 0, 0];
    let glyphs = [Vec::new(), looping, truncated, bad_component];
    let data = build(&glyphs, 4, 1, &format4_subtable(), false);
    let font = Font::parse(&data).unwrap();
    let size = font.size(1000);
    assert_eq!(font.outline(1, &size).len(), 0, "a self-referencing composite stops at the depth limit");
    assert_eq!(font.outline(2, &size).len(), 0, "a truncated simple glyph draws nothing");
    assert_eq!(font.outline(3, &size).len(), 0, "a component cut off mid-record draws nothing");
    assert_eq!(font.outline(999, &size).len(), 0, "a glyph past loca draws nothing");
    let no_cmap = build(&glyphs, 4, 7, &format4_subtable(), false);
    assert_eq!(Font::parse(&no_cmap).unwrap().glyph_index('A'), 0, "(3, 7) is not a Unicode encoding");
    assert_eq!(nth_point(&font.outline(1, &size), -1), None);
}

#[test]
fn readers_are_big_endian_and_bounds_checked() {
    let data = [0x12, 0x34, 0xFF, 0xFE, 0x40, 0x00];
    assert_eq!((u16_at(&data, 0), i16_at(&data, 2), u32_at(&data, 0)), (Some(0x1234), Some(-2), Some(0x1234_FFFE)));
    assert_eq!((u16_at(&data, 5), u32_at(&data, 3)), (None, None));
    let mut reader = Reader { data: &data, pos: 0 };
    assert_eq!((reader.u8(), reader.u16(), reader.u8()), (Some(0x12), Some(0x34FF), Some(0xFE)));
    assert_eq!(reader.f2dot14(), Some(1.0));
    assert_eq!((reader.u8(), reader.u16(), reader.f2dot14()), (None, None, None));
    let quarter_turn = Placement { matrix: [0.0, 1.0, -1.0, 0.0], dx: 10.0, dy: 20.0 };
    assert_eq!(quarter_turn.apply(3.0, 4.0), (6.0, 23.0), "(x, y) to (10 - y, 20 + x)");
    let mut flags_only = Reader { data: &[], pos: 0 };
    assert_eq!(coordinates(&mut flags_only, &[0x02], 0x02, 0x10), None);
    assert_eq!(component_matrix(&mut Reader { data: &[0x20, 0], pos: 0 }, 0x0008), Some([0.5, 0.0, 0.0, 0.5]));
    assert_eq!(component_matrix(&mut Reader { data: &[], pos: 0 }, 0), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(component_matrix(&mut Reader { data: &[0x20, 0], pos: 0 }, 0x0040), None);
}
