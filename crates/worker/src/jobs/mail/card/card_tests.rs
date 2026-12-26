//! Tests of [`super`]: the drawn card against Pillow's (positions, white stems, untouched
//! background), multi-line text, clipping, odd and huge text, masks and Pillow's blend.

use super::*;

/// The sample card the Pillow comparison used.
const ASHA: Card<'static> =
    Card { name: "Asha Menon", hashtag: "#cybersecurity", karma: "200", code: "AB12CD34", month: "July/W2" };

/// A card with every string empty.
const BLANK: Card<'static> = Card { name: "", hashtag: "", karma: "", code: "", month: "" };

/// The RGB value at (`x`, `y`).
fn pixel(image: &Rgb, x: usize, y: usize) -> [u8; 3] {
    let at = (y * image.width + x) * 3;
    [image.pixels[at], image.pixels[at + 1], image.pixels[at + 2]]
}

/// The box (left, top, right, bottom; right and bottom exclusive, like Pillow's `getbbox`) of
/// pixels inside `region` that differ from the background by more than 40 on some channel.
fn ink_box(image: &Rgb, (x0, y0, x1, y1): (usize, usize, usize, usize)) -> Option<(usize, usize, usize, usize)> {
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for y in y0..y1 {
        for x in x0..x1 {
            let (drawn, original) = (pixel(image, x, y), pixel(&BACKGROUND, x, y));
            if drawn.iter().zip(original).any(|(&new, old)| new.abs_diff(old) > 40) {
                let (left, top, right, bottom) = found.unwrap_or((x, y, x + 1, y + 1));
                found = Some((left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)));
            }
        }
    }
    found
}

/// Whether rows `rows` of `image` equal the background's.
fn rows_untouched(image: &Rgb, rows: std::ops::Range<usize>) -> bool {
    let span = rows.start * image.width * 3..rows.end * image.width * 3;
    image.pixels[span.clone()] == BACKGROUND.pixels[span]
}

/// Deterministic pseudo-random text of `len` characters from all of Unicode.
fn random_text(len: usize, seed: &mut u32) -> String {
    (0..len)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 17;
            *seed ^= *seed << 5;
            let code = match *seed % 4 {
                0 => *seed % 0x80,
                1 => *seed % 0x800,
                2 => *seed % 0x1_0000,
                _ => *seed % 0x11_0000,
            };
            char::from_u32(code).unwrap_or('\u{FFFD}')
        })
        .collect()
}

#[test]
fn blend_rounds_like_pillow() {
    for background in 0..=255u8 {
        for alpha in 0..=255u8 {
            let exact = (f64::from(background) * f64::from(255 - alpha) + 255.0 * f64::from(alpha)) / 255.0;
            assert_eq!(f64::from(blend(background, 255, alpha)), exact.round(), "{background} {alpha}");
        }
    }
    assert_eq!((blend(0, 255, 0), blend(0, 255, 255), blend(0, 255, 128), blend(10, 0, 255)), (0, 255, 128, 0));
}

#[test]
fn the_background_is_djangos_card_in_rgb() {
    assert_eq!((BACKGROUND.width, BACKGROUND.height, BACKGROUND.pixels.len()), (1200, 675, 1200 * 675 * 3));
    // Values Pillow reads from karmacard.png after convert('RGB').
    assert_eq!(pixel(&BACKGROUND, 10, 10), [0, 141, 65]);
    assert_eq!(pixel(&BACKGROUND, 1199, 674), [0, 141, 65]);
    assert_eq!(pixel(&BACKGROUND, 300, 600), [0, 0, 0]);
}

#[test]
fn fields_follow_django() {
    let positions: Vec<(&str, i32, i32, u16)> = fields(&ASHA).iter().map(|(t, f)| (*t, f.x, f.y, f.size)).collect();
    assert_eq!(
        positions,
        [
            ("Asha Menon", 135, 250, 60),
            ("#cybersecurity", 135, 450, 45),
            ("200", 920, 135, 45),
            ("AB12CD34", 135, 135, 20),
            ("July/W2", 135, 375, 30)
        ]
    );
}

#[test]
fn draw_returns_a_1200_by_675_rgb_png() {
    let png = draw(&ASHA);
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(png[25], 2, "colour type RGB");
    let decoded = png::decode(&png).unwrap();
    assert_eq!(decoded, render(&ASHA));
    assert_eq!(png::decode(&draw(&BLANK)).unwrap(), *BACKGROUND, "nothing to draw leaves the background");
}

#[test]
fn text_lands_where_pillow_puts_it() {
    let card = render(&ASHA);
    // Pillow 10.1.0 (basic layout) ink boxes for the same card; hinting moves edges up to 1 px.
    let expected = [
        ((100, 230, 1000, 340), (136, 261, 461, 307)),
        ((100, 440, 760, 520), (137, 458, 422, 501)),
        ((900, 120, 1010, 190), (922, 145, 993, 177)),
        ((120, 125, 400, 165), (135, 140, 229, 154)),
        ((100, 365, 700, 420), (136, 380, 244, 409)),
    ];
    for (region, pillow) in expected {
        let ours = ink_box(&card, region).unwrap();
        let off = [
            ours.0.abs_diff(pillow.0),
            ours.1.abs_diff(pillow.1),
            ours.2.abs_diff(pillow.2),
            ours.3.abs_diff(pillow.3),
        ];
        assert!(off.iter().all(|&d| d <= 1), "{ours:?} vs Pillow's {pillow:?}");
    }
    // Stems Pillow draws pure white ('h' of Asha, 'n' of Menon), and the gap before the 'A'.
    for (x, y) in [(208, 262), (208, 280), (208, 300), (426, 288), (458, 305)] {
        assert_eq!(pixel(&card, x, y), [255; 3], "({x}, {y})");
    }
    assert_eq!(pixel(&card, 137, 270), [0; 3]);
    let white = (250..330).flat_map(|y| (135..470).map(move |x| (x, y))).filter(|&(x, y)| pixel(&card, x, y)[0] >= 250);
    let white = white.count();
    assert!((2100..2270).contains(&white), "{white} near-white name pixels; Pillow has 2183");
    assert!(rows_untouched(&card, 0..135) && rows_untouched(&card, 520..675), "far from the text nothing changes");
}

#[test]
fn a_newline_starts_a_line_one_line_height_lower() {
    let one = render(&Card { name: "A", ..BLANK });
    let two = render(&Card { name: "A\nA", ..BLANK });
    // Line height at 60 px: ascender 56 + Pillow's spacing 4.
    for y in 255..315 {
        for x in 130..180 {
            assert_eq!(pixel(&two, x, y + 60), pixel(&one, x, y), "({x}, {y})");
        }
    }
    let below_the_card = render(&Card { month: &format!("{}X", "\n".repeat(30)), ..BLANK });
    assert_eq!(below_the_card, *BACKGROUND);
    let many_lines = "x\n".repeat(100_000);
    assert!(rows_untouched(&render(&Card { code: &many_lines, ..BLANK }), 0..130));
}

#[test]
fn long_text_runs_off_the_card_and_is_clipped() {
    let karma = render(&Card { karma: "8888888888888888", ..BLANK });
    assert!(ink_box(&karma, (1150, 120, 1200, 190)).is_some(), "the text reaches the right edge");
    assert!(rows_untouched(&karma, 0..135), "nothing above the line moves");
    let huge = "W".repeat(1_000_000);
    let card = render(&Card { name: &huge, hashtag: &huge, karma: &huge, code: &huge, month: &huge });
    assert_eq!((card.width, card.height), (1200, 675));
}

#[test]
fn repeated_zero_width_glyphs_draw_once() {
    let once = render(&Card { name: "a\u{301}", ..BLANK });
    let flood = format!("a{}", "\u{301}".repeat(200_000));
    assert_eq!(render(&Card { name: &flood, ..BLANK }), once);
}

#[test]
fn odd_text_never_panics() {
    let odd = [
        "",
        " ",
        "\n",
        "\r\n\t\0\u{1}\u{7f}",
        "🚀🔥👩‍💻",
        "അമ്മ മലയാളം",
        "العربية עברית",
        "中文 日本語 한국어",
        "e\u{301}\u{302}\u{303}",
        "\u{200b}\u{200d}\u{feff}\u{fffd}\u{ffff}\u{10ffff}",
        "\u{202e}reversed",
    ];
    for text in odd {
        let card = render(&Card { name: text, hashtag: text, karma: text, code: text, month: text });
        assert_eq!(card.pixels.len(), 1200 * 675 * 3, "{text:?}");
    }
    let mut seed = 0x9E37_79B9;
    for len in 0..150 {
        let text = random_text(len % 50, &mut seed);
        let card = render(&Card { name: &text, hashtag: &text, karma: &text, code: &text, month: &text });
        assert_eq!(card.pixels.len(), 1200 * 675 * 3, "{text:?}");
    }
    assert_eq!(png::decode(&draw(&Card { name: "🚀\n\n\u{0}", ..BLANK })).unwrap().width, 1200);
}

#[test]
fn masks_combine_by_maximum_and_clip_at_every_edge() {
    let mut canvas = Rgb { width: 4, height: 3, pixels: vec![0; 36] };
    let mut mask = Mask::new(&canvas, -5, 2);
    assert_eq!((mask.top, mask.alpha.len()), (0, 8), "rows above the canvas are cut");
    let coverage = Coverage { left: -1, top: -1, width: 3, height: 3, alpha: vec![10, 20, 30, 40, 50, 60, 70, 80, 90] };
    mask.add(&coverage, 0, 1); // covers columns -1..2, rows 0..3: the left column and last row fall off
    mask.add(&Coverage { alpha: vec![45; 9], ..coverage.clone() }, 0, 1);
    assert_eq!(mask.alpha, [45, 45, 0, 0, 50, 60, 0, 0]);
    mask.add(&coverage, 4, 1); // only its first column (x = 3) is on the canvas
    mask.add(&coverage, 10, 1); // entirely to the right
    mask.add(&coverage, -10, 1); // entirely to the left
    assert_eq!(mask.alpha, [45, 45, 0, 10, 50, 60, 0, 40]);
    mask.paint(&mut canvas);
    assert_eq!(pixel(&canvas, 1, 1), [60; 3]);
    assert_eq!(pixel(&canvas, 2, 1), [0; 3]);
    assert_eq!(pixel(&canvas, 0, 2), [0; 3], "rows below the mask are left alone");
    assert_eq!(Mask::new(&canvas, 3, 9).alpha.len(), 0, "rows below the canvas are cut");
    assert_eq!(Mask::new(&canvas, 2, 1).alpha.len(), 0);
}
