//! Text in the PDF's standard fonts: the `WinAnsiEncoding` byte of a
//! character and the width of a string, from Adobe's AFM metrics for
//! Helvetica and Helvetica-Bold (Helvetica-Oblique has Helvetica's widths).
//! The same numbers ReportLab measures with, so text placed from its right
//! edge or its centre lands where Django's receipt put it.

use super::Font;

/// The `WinAnsiEncoding` byte that draws `c`, or `None` for a character the
/// standard fonts cannot draw.
///
/// ```
/// use platform::pdf::win_ansi;
/// assert_eq!((win_ansi('A'), win_ansi('µ'), win_ansi('€')), (Some(b'A'), Some(0xB5), Some(0x80)));
/// assert_eq!((win_ansi('₹'), win_ansi('\n')), (None, None));
/// ```
#[must_use]
pub fn win_ansi(c: char) -> Option<u8> {
    let code = u32::from(c);
    if (0x20..=0x7E).contains(&code) || (0xA0..=0xFF).contains(&code) {
        return u8::try_from(code).ok();
    }
    let byte = match c {
        '€' => 0x80,
        '‚' => 0x82,
        'ƒ' => 0x83,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        'ˆ' => 0x88,
        '‰' => 0x89,
        'Š' => 0x8A,
        '‹' => 0x8B,
        'Œ' => 0x8C,
        'Ž' => 0x8E,
        '\u{2018}' => 0x91,
        '\u{2019}' => 0x92,
        '\u{201C}' => 0x93,
        '\u{201D}' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '˜' => 0x98,
        '™' => 0x99,
        'š' => 0x9A,
        '›' => 0x9B,
        'œ' => 0x9C,
        'ž' => 0x9E,
        'Ÿ' => 0x9F,
        _ => return None,
    };
    Some(byte)
}

/// The bytes that draw `text`: a character the fonts cannot draw becomes `?`.
#[must_use]
pub fn encode(text: &str) -> Vec<u8> {
    text.chars().map(|c| win_ansi(c).unwrap_or(b'?')).collect()
}

/// The width of `text` in points, set in `font` at `size`.
///
/// ```
/// use platform::pdf::{Font, string_width};
/// assert!((string_width("INVOICE", Font::HelveticaBold, 16.0) - 65.792).abs() < 1e-9);
/// assert_eq!(string_width("Rs.", Font::Helvetica, 10.0), string_width("Rs.", Font::HelveticaOblique, 10.0));
/// ```
#[must_use]
pub fn string_width(text: &str, font: Font, size: f64) -> f64 {
    let table = match font {
        Font::Helvetica | Font::HelveticaOblique => &HELVETICA,
        Font::HelveticaBold => &HELVETICA_BOLD,
    };
    let units: u32 =
        encode(text).iter().map(|&b| b.checked_sub(32).map_or(0, |i| u32::from(table[usize::from(i)]))).sum();
    f64::from(units) * size / 1000.0
}

/// Advance widths (1/1000 em) of the `WinAnsiEncoding` codes 32 to 255, as
/// ReportLab's `_fontdata_widths_*` give them for the encoding's glyphs.
const HELVETICA: [u16; 224] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556,
    556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833,
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556,
    556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334,
    260, 334, 584, 350, 556, 350, 222, 556, 333, 1000, 556, 556, 333, 1000, 667, 333, 1000, 350, 611, 350, 350, 222,
    222, 333, 333, 350, 556, 1000, 333, 1000, 500, 333, 944, 350, 500, 667, 278, 333, 556, 556, 556, 556, 260, 556,
    333, 737, 370, 556, 584, 333, 737, 333, 400, 584, 333, 333, 333, 556, 537, 278, 333, 333, 365, 556, 834, 834, 834,
    611, 667, 667, 667, 667, 667, 667, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278, 722, 722, 778, 778, 778, 778,
    778, 584, 778, 722, 722, 722, 722, 667, 667, 611, 556, 556, 556, 556, 556, 556, 889, 500, 556, 556, 556, 556, 278,
    278, 278, 278, 556, 556, 556, 556, 556, 556, 556, 584, 611, 556, 556, 556, 556, 500, 556, 500,
];
/// Helvetica-Bold's widths, as [`HELVETICA`].
const HELVETICA_BOLD: [u16; 224] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556,
    556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833,
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611,
    556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389,
    280, 389, 584, 350, 556, 350, 278, 556, 500, 1000, 556, 556, 333, 1000, 667, 333, 1000, 350, 611, 350, 350, 278,
    278, 500, 500, 350, 556, 1000, 333, 1000, 556, 333, 944, 350, 500, 667, 278, 333, 556, 556, 556, 556, 280, 556,
    333, 737, 370, 556, 584, 333, 737, 333, 400, 584, 333, 333, 333, 611, 556, 278, 333, 333, 365, 556, 834, 834, 834,
    611, 722, 722, 722, 722, 722, 722, 1000, 722, 667, 667, 667, 667, 278, 278, 278, 278, 722, 722, 778, 778, 778, 778,
    778, 584, 778, 722, 722, 722, 722, 667, 667, 611, 556, 556, 556, 556, 556, 556, 889, 556, 556, 556, 556, 556, 278,
    278, 278, 278, 611, 611, 611, 611, 611, 611, 611, 584, 611, 611, 611, 611, 611, 556, 611, 556,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_ascii_and_latin1_map_to_themselves() {
        for c in (' '..='~').chain('\u{A0}'..='ÿ') {
            assert_eq!(win_ansi(c).map(char::from), Some(c));
        }
        for c in ['\u{7F}', '\u{81}', '\u{9D}', '\t', '₹', 'ā', '😀'] {
            assert_eq!(win_ansi(c), None, "{c:?}");
        }
    }

    #[test]
    fn the_windows_range_carries_the_typographic_marks() {
        assert_eq!(encode("‘a’ “b” – — • …"), b"\x91a\x92 \x93b\x94 \x96 \x97 \x95 \x85");
        assert_eq!(encode("₹ 5"), b"? 5");
    }

    #[test]
    fn widths_match_the_afm_metrics() {
        // AFM: Helvetica space 278, "A" 667, "W" 944; Helvetica-Bold "A" 722, "i" 278.
        assert!((string_width(" AW", Font::Helvetica, 1000.0) - 1889.0).abs() < 1e-9);
        assert!((string_width("Ai", Font::HelveticaBold, 1000.0) - 1000.0).abs() < 1e-9);
        assert!((string_width("µ", Font::Helvetica, 1000.0) - 556.0).abs() < 1e-9);
        assert!((string_width("₹", Font::Helvetica, 1000.0) - 556.0).abs() < 1e-9, "drawn as ?");
        assert!(string_width("", Font::HelveticaBold, 12.0).abs() < 1e-12);
        assert!((string_width("1,000.00", Font::Helvetica, 10.0) - 38.92).abs() < 1e-9);
    }
}
