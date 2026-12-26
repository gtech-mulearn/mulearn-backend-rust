//! Anti-aliased filling of glyph outlines, the job FreeType's smooth rasteriser does for Pillow.
//!
//! Ports the glyph rendering behind `utils/karma_voucher.py:generate_karma_voucher` (Pillow 10.1.0
//! renders each glyph with FreeType's `FT_RENDER_MODE_NORMAL`). Quadratic curves are flattened into
//! lines, and each line adds its signed area to an accumulation buffer, as font-rs does; summing a
//! row gives each pixel's exact coverage. The absolute sum, capped at full coverage, is the
//! non-zero rule.

use super::font::{Contour, Point};

/// Widest or tallest glyph bitmap made, in pixels; anything bigger is a broken outline.
const MAX_SIDE: f32 = 4096.0;

/// Most lines a quadratic curve is split into.
const MAX_CURVE_STEPS: usize = 64;

/// A glyph's coverage bitmap, positioned relative to the glyph origin (pen x, baseline y).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Columns from the origin to the bitmap's left edge (may be negative).
    pub left: i32,
    /// Rows from the baseline down to the bitmap's top edge (negative: above the baseline).
    pub top: i32,
    /// Columns.
    pub width: usize,
    /// Rows.
    pub height: usize,
    /// `width * height` coverage values, 0 (none) to 255 (full), top row first.
    pub alpha: Vec<u8>,
}

/// The signed-area accumulation buffer one glyph is drawn into.
struct Accumulator {
    width: usize,
    height: usize,
    cells: Vec<f32>,
}

/// Fills `contours` (pixels, y up, origin at the glyph origin) with the non-zero rule.
/// `None` when there is nothing to draw (no points, or an absurdly large outline).
pub fn rasterize(contours: &[Contour]) -> Option<Coverage> {
    let mut points = contours.iter().flatten().map(|p| (p.x, -p.y));
    let first = points.next()?;
    let (min_x, min_y, max_x, max_y) = points.fold((first.0, first.1, first.0, first.1), |(x0, y0, x1, y1), (x, y)| {
        (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
    });
    let (left, top) = (min_x.floor(), min_y.floor());
    let (right, bottom) = (max_x.ceil(), max_y.ceil());
    if !(right - left < MAX_SIDE && bottom - top < MAX_SIDE) {
        return None;
    }
    // One spare column: a line's area can spill one cell past the rightmost pixel it crosses.
    let (width, height) = ((right - left) as usize + 1, (bottom - top) as usize);
    let mut accumulator = Accumulator { width, height, cells: vec![0.0; width * height] };
    let (max_x, max_y) = ((width - 1) as f32, height as f32);
    let to_cells = |p: Point| ((p.x - left).clamp(0.0, max_x), (-p.y - top).clamp(0.0, max_y));
    for contour in contours {
        trace(contour, to_cells, &mut accumulator);
    }
    Some(Coverage { left: left as i32, top: top as i32, width, height, alpha: accumulator.finish() })
}

/// Draws one closed TrueType contour: on-curve points joined by lines, off-curve points as
/// quadratic controls, with the implied on-curve midpoint between two consecutive controls.
fn trace(contour: &[Point], to_cells: impl Fn(Point) -> (f32, f32), accumulator: &mut Accumulator) {
    let (Some(&first), Some(&last)) = (contour.first(), contour.last()) else { return };
    let midpoint = |a: (f32, f32), b: (f32, f32)| (a.0.midpoint(b.0), a.1.midpoint(b.1));
    let start = match (first.on_curve, last.on_curve) {
        (true, _) => to_cells(first),
        (false, true) => to_cells(last),
        (false, false) => midpoint(to_cells(last), to_cells(first)),
    };
    let (mut pen, mut control) = (start, None);
    for &point in contour {
        let here = to_cells(point);
        match (point.on_curve, control) {
            (true, None) => accumulator.line(pen, here),
            (true, Some(c)) => accumulator.quad(pen, c, here),
            (false, None) => {
                control = Some(here);
                continue;
            }
            (false, Some(c)) => {
                let implied = midpoint(c, here);
                accumulator.quad(pen, c, implied);
                pen = implied;
                control = Some(here);
                continue;
            }
        }
        pen = here;
        control = None;
    }
    match control {
        Some(c) => accumulator.quad(pen, c, start),
        None => accumulator.line(pen, start),
    }
}

impl Accumulator {
    /// Adds the signed area of the line from `p0` to `p1` (cell units, y down; downward lines
    /// count positive) to the cells it crosses.
    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if (p1.1 - p0.1).abs() <= f32::EPSILON {
            return; // flat lines add no area
        }
        let (direction, (x0, y0), (x1, y1)) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (x1 - x0) / (y1 - y0);
        let max_x = (self.width - 1) as f32;
        let mut x = x0;
        for row in (y0 as usize)..(y1.ceil() as usize).min(self.height) {
            let dy = ((row + 1) as f32).min(y1) - (row as f32).max(y0);
            // Clamped: rounding drift must not step outside the row (both ends are inside it).
            let x_next = (x + dxdy * dy).clamp(0.0, max_x);
            let area = dy * direction;
            let (xa, xb) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let (xa_floor, xb_ceil) = (xa.floor(), xb.ceil());
            let (ia, ib) = (xa_floor as usize, xb_ceil as usize);
            let base = row * self.width;
            if ib <= ia + 1 {
                // Inside one column: split by the line's mean position in it.
                let right_share = x.midpoint(x_next) - xa_floor;
                self.add(base + ia, area * (1.0 - right_share));
                self.add(base + ia + 1, area * right_share);
            } else {
                // Across columns: a triangle in the first, trapezoids between, a triangle in the last.
                let slope = (xb - xa).recip();
                let xa_frac = xa - xa_floor;
                let first = 0.5 * slope * (1.0 - xa_frac) * (1.0 - xa_frac);
                let xb_frac = xb - xb_ceil + 1.0;
                let last = 0.5 * slope * xb_frac * xb_frac;
                self.add(base + ia, area * first);
                if ib == ia + 2 {
                    self.add(base + ia + 1, area * (1.0 - first - last));
                } else {
                    let second = slope * (1.5 - xa_frac);
                    self.add(base + ia + 1, area * (second - first));
                    for column in ia + 2..ib - 1 {
                        self.add(base + column, area * slope);
                    }
                    let before_last = second + (ib - ia - 3) as f32 * slope;
                    self.add(base + ib - 1, area * (1.0 - before_last - last));
                }
                self.add(base + ib, area * last);
            }
            x = x_next;
        }
    }

    /// Flattens the quadratic curve `p0`–`p1`–`p2` into lines. Like FreeType's `gray_render_conic`,
    /// it halves the step until the curve strays at most 1/32 px from its chords: the deviation
    /// `p0 − 2·p1 + p2` shrinks fourfold per halving and must end up at most 1/4 px.
    fn quad(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32)) {
        let deviation = (p0.0 - 2.0 * p1.0 + p2.0).abs().max((p0.1 - 2.0 * p1.1 + p2.1).abs());
        let mut steps = 1;
        while deviation > 0.25 * (steps * steps) as f32 && steps < MAX_CURVE_STEPS {
            steps *= 2;
        }
        let mut from = p0;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let u = 1.0 - t;
            let to =
                (u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0, u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1);
            self.line(from, to);
            from = to;
        }
    }

    /// Adds `area` to cell `index` (ignored if out of range).
    fn add(&mut self, index: usize, area: f32) {
        if let Some(cell) = self.cells.get_mut(index) {
            *cell += area;
        }
    }

    /// Sums each row into coverage: |running sum| × 256, capped at 255, as FreeType quantises it.
    fn finish(self) -> Vec<u8> {
        let mut alpha = Vec::with_capacity(self.cells.len());
        for row in self.cells.chunks_exact(self.width) {
            let mut sum = 0.0f32;
            alpha.extend(row.iter().map(|&cell| {
                sum += cell;
                (sum.abs() * 256.0).min(255.0) as u8
            }));
        }
        alpha
    }
}

#[cfg(test)]
#[path = "raster_tests.rs"]
mod tests;
