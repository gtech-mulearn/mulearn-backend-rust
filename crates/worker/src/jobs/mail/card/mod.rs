//! The karma voucher card image, attached to the voucher mail.
//!
//! Ports `utils/karma_voucher.py:generate_karma_voucher`. Django opens `karmacard.png` (1200×675)
//! with Pillow 10.1.0, converts it to RGB and draws five strings in white Roboto Light, each with
//! `draw.text((x, y), text, font=ImageFont.truetype(..., size))`: the name at (135, 250), 60 px;
//! the hashtag at (135, 450), 45 px; the karma at (920, 135), 45 px; the code at (135, 135), 20 px;
//! the month at (135, 375), 30 px. Pillow's default anchor "la" puts `x` at the pen start and `y`
//! on the ascender line. This module draws the same card in safe Rust: [`font`] and [`cmap`]
//! read the embedded TrueType font, [`raster`] fills the glyph outlines, [`png`] reads the
//! background and writes the result.
//!
//! Text that does not fit runs off the card and is clipped; a `\n` starts a new line as in
//! Pillow's multi-line text. Intended differences from Django:
//! - the card is a PNG (8-bit RGB), not a JPEG: there is no JPEG encoder here;
//! - glyph outlines are not hinted, so horizontal edges can sit up to half a pixel off Pillow's
//!   grid-snapped ones; glyph positions and advances match Pillow's.

mod cmap;
mod font;
mod png;
mod raster;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use font::{Font, Size};
use png::Rgb;
use raster::Coverage;

/// Django's `api/dashboard/karma_voucher/fonts/Roboto-Light.ttf`.
static FONT_BYTES: &[u8] = include_bytes!("../../../../assets/Roboto-Light.ttf");

/// Django's `api/dashboard/karma_voucher/assets/karmacard.png`.
static BACKGROUND_BYTES: &[u8] = include_bytes!("../../../../assets/karmacard.png");

/// The embedded font, parsed once.
static FONT: LazyLock<Font<'static>> =
    LazyLock::new(|| Font::parse(FONT_BYTES).expect("the embedded Roboto-Light.ttf parses"));

/// The embedded background as RGB, decoded once.
static BACKGROUND: LazyLock<Rgb> =
    LazyLock::new(|| png::decode(BACKGROUND_BYTES).expect("the embedded karmacard.png decodes"));

/// Pillow's default `spacing` between the lines of multi-line text, in pixels.
const LINE_SPACING: i32 = 4;

/// The text colour on every channel: Django draws with `fill=(255, 255, 255)`.
const INK: u8 = 255;

/// What the card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Card<'a> {
    /// The member's name, the largest text.
    pub name: &'a str,
    /// The hashtag line under the month.
    pub hashtag: &'a str,
    /// The karma amount, top right.
    pub karma: &'a str,
    /// The voucher code, top left in small print.
    pub code: &'a str,
    /// The month (and week) the voucher is for.
    pub month: &'a str,
}

/// Where one string goes: Pillow's `draw.text((x, y), ...)` at `size` pixels per em.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Field {
    x: i32,
    y: i32,
    size: u16,
}

/// The card's five strings in Django's drawing order (later ones paint over earlier ones).
fn fields<'a>(card: &Card<'a>) -> [(&'a str, Field); 5] {
    [
        (card.name, Field { x: 135, y: 250, size: 60 }),
        (card.hashtag, Field { x: 135, y: 450, size: 45 }),
        (card.karma, Field { x: 920, y: 135, size: 45 }),
        (card.code, Field { x: 135, y: 135, size: 20 }),
        (card.month, Field { x: 135, y: 375, size: 30 }),
    ]
}

/// The card as PNG bytes (8-bit RGB, 1200x675).
///
/// Never panics on any text: empty, very long, emoji, scripts the font lacks (drawn as its
/// .notdef box, as Pillow does) and control characters all just draw or clip.
pub fn draw(card: &Card<'_>) -> Vec<u8> {
    png::encode(&render(card))
}

/// The card as RGB pixels: the background with the five strings drawn on it.
fn render(card: &Card<'_>) -> Rgb {
    let mut canvas = BACKGROUND.clone();
    for (text, field) in fields(card) {
        draw_text(&mut canvas, &FONT, text, field);
    }
    canvas
}

/// Draws `text` as Pillow's `ImageDraw.text` does: each `\n`-separated line on its own, the
/// next one `ascender + 4` pixels lower (Pillow's `textbbox("A")` bottom plus its default
/// spacing; Roboto's "A" sits on the baseline, so that bottom is the ascender).
fn draw_text(canvas: &mut Rgb, font: &Font<'_>, text: &str, field: Field) {
    let size = font.size(field.size);
    let mut glyphs = HashMap::new();
    let mut top = field.y;
    for line in text.split('\n') {
        if top >= canvas.height as i32 {
            break; // every later line is lower still
        }
        draw_line(canvas, font, &size, &mut glyphs, line, (field.x, top));
        top = top.saturating_add(size.ascender + LINE_SPACING);
    }
}

/// Draws one line from pen `x`, its ascender line at `top`: glyph coverages are combined by their
/// maximum (as Pillow builds its text mask), then the mask blends white onto the canvas.
/// `glyphs` caches each glyph's coverage at this size, since pens are whole pixels.
fn draw_line(
    canvas: &mut Rgb,
    font: &Font<'_>,
    size: &Size,
    glyphs: &mut HashMap<u16, Option<Coverage>>,
    line: &str,
    (x, top): (i32, i32),
) {
    let baseline = top.saturating_add(size.ascender);
    let mut mask = Mask::new(canvas, baseline.saturating_sub(size.top), baseline.saturating_add(size.bottom));
    if mask.alpha.is_empty() {
        return;
    }
    // A glyph drawn twice at one pen changes nothing: skipping repeats bounds the work on
    // floods of zero-width characters.
    let mut drawn = HashSet::new();
    let mut pen = x;
    for ch in line.chars() {
        if pen.saturating_add(size.left) >= canvas.width as i32 {
            break; // advances never go left, so nothing after this can show
        }
        let glyph = font.glyph_index(ch);
        if drawn.insert((pen, glyph))
            && let Some(coverage) = glyphs.entry(glyph).or_insert_with(|| raster::rasterize(&font.outline(glyph, size)))
        {
            mask.add(coverage, pen, baseline);
        }
        pen = pen.saturating_add(font.advance(glyph, size));
    }
    mask.paint(canvas);
}

/// A text mask over the canvas rows `top..top + rows`, full canvas width.
struct Mask {
    top: i32,
    width: usize,
    alpha: Vec<u8>,
}

impl Mask {
    /// An empty mask over rows `top..bottom`, clipped to the canvas.
    fn new(canvas: &Rgb, top: i32, bottom: i32) -> Self {
        let top = top.clamp(0, canvas.height as i32);
        let rows = (bottom.clamp(0, canvas.height as i32) - top).max(0) as usize;
        Mask { top, width: canvas.width, alpha: vec![0; rows * canvas.width] }
    }

    /// Combines a glyph's coverage, its origin at (`pen`, `baseline`), by the maximum; whatever
    /// falls outside the mask is clipped.
    fn add(&mut self, coverage: &Coverage, pen: i32, baseline: i32) {
        let rows = self.alpha.len() / self.width;
        let left = i64::from(pen) + i64::from(coverage.left);
        let first_column = usize::try_from(-left).unwrap_or(0).min(coverage.width);
        let last_column = usize::try_from(self.width as i64 - left).unwrap_or(0).min(coverage.width);
        if first_column >= last_column {
            return;
        }
        for (row, source) in coverage.alpha.chunks_exact(coverage.width).enumerate() {
            let y = i64::from(baseline) + i64::from(coverage.top) + row as i64 - i64::from(self.top);
            let Some(y) = usize::try_from(y).ok().filter(|&y| y < rows) else { continue };
            let start = y * self.width + (left + first_column as i64) as usize;
            let target = &mut self.alpha[start..start + (last_column - first_column)];
            for (cell, &value) in target.iter_mut().zip(&source[first_column..last_column]) {
                *cell = (*cell).max(value);
            }
        }
    }

    /// Blends [`INK`] onto the canvas through the mask.
    fn paint(&self, canvas: &mut Rgb) {
        let start = self.top as usize * self.width * 3;
        let pixels = canvas.pixels[start..].as_chunks_mut::<3>().0.iter_mut();
        for (pixel, &alpha) in pixels.zip(&self.alpha).filter(|&(_, &alpha)| alpha > 0) {
            for channel in pixel {
                *channel = blend(*channel, INK, alpha);
            }
        }
    }
}

/// Pillow's `BLEND` in `fill_mask_L`: `(background·(255 − alpha) + ink·alpha) / 255`, rounded with
/// its `DIV255` shift trick.
fn blend(background: u8, ink: u8, alpha: u8) -> u8 {
    let alpha = u32::from(alpha);
    let sum = u32::from(background) * (255 - alpha) + u32::from(ink) * alpha + 128;
    (((sum >> 8) + sum) >> 8) as u8
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
