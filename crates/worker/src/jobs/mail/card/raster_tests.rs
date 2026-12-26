//! Unit tests of [`super`]: exact coverage of simple shapes, the non-zero rule, curve flattening
//! and degenerate outlines.

use super::*;

/// A contour of on-curve points (pixels, y up).
fn polygon(points: &[(f32, f32)]) -> Contour {
    points.iter().map(|&(x, y)| Point { x, y, on_curve: true }).collect()
}

/// Total coverage in pixels (255 = one full pixel).
fn area(coverage: &Coverage) -> f32 {
    coverage.alpha.iter().map(|&a| f32::from(a)).sum::<f32>() / 255.0
}

/// Coverage rows without the spare right column.
fn rows(coverage: &Coverage) -> Vec<Vec<u8>> {
    coverage.alpha.chunks_exact(coverage.width).map(|row| row[..coverage.width - 1].to_vec()).collect()
}

#[test]
fn a_square_on_the_grid_is_fully_covered() {
    // y up: the square spans rows 1–3 above the baseline, so its bitmap starts 3 rows up.
    let coverage = rasterize(&[polygon(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)])]).unwrap();
    assert_eq!((coverage.left, coverage.top, coverage.width, coverage.height), (1, -3, 3, 2));
    assert_eq!(coverage.alpha, [255, 255, 0, 255, 255, 0]);
}

#[test]
fn partial_pixels_get_their_exact_area() {
    let coverage = rasterize(&[polygon(&[(0.5, 0.5), (2.5, 0.5), (2.5, 2.5), (0.5, 2.5)])]).unwrap();
    assert_eq!(rows(&coverage), [[64, 128, 64], [128, 255, 128], [64, 128, 64]]);
    // A triangle with legs of 4 px: its coverage adds up to its area, 8 px.
    let triangle = rasterize(&[polygon(&[(0.0, 0.0), (4.0, 0.0), (0.0, 4.0)])]).unwrap();
    assert!((area(&triangle) - 8.0).abs() < 0.02, "{}", area(&triangle));
    // A long, shallow edge crosses many columns in one row.
    let sliver = rasterize(&[polygon(&[(0.0, 0.0), (9.0, 0.0), (9.0, 1.0)])]).unwrap();
    assert!((area(&sliver) - 4.5).abs() < 0.02, "{}", area(&sliver));
}

#[test]
fn overlaps_fill_once_and_reversed_contours_cut_holes() {
    let outer = polygon(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)]);
    let same_way = polygon(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)]);
    let reversed = polygon(&[(1.0, 1.0), (1.0, 3.0), (3.0, 3.0), (3.0, 1.0)]);
    let doubled = rasterize(&[outer.clone(), same_way]).unwrap();
    assert!(
        doubled.alpha.as_chunks::<5>().0.iter().all(|row| row[..4] == [255; 4]),
        "non-zero: winding 2 is still full"
    );
    let ring = rasterize(&[outer, reversed]).unwrap();
    assert_eq!(rows(&ring), [[255; 4], [255, 0, 0, 255], [255, 0, 0, 255], [255; 4]]);
}

#[test]
fn quadratic_curves_are_flattened() {
    // The segment under a parabola from (0, 0) to (4, 0) with its control at (2, 4) has area 16/3;
    // its deviation of 8 px takes 8 chords, whose polygon has 1/64 less.
    let hump = vec![
        Point { x: 0.0, y: 0.0, on_curve: true },
        Point { x: 2.0, y: 4.0, on_curve: false },
        Point { x: 4.0, y: 0.0, on_curve: true },
    ];
    let coverage = rasterize(std::slice::from_ref(&hump)).unwrap();
    assert!((area(&coverage) - 16.0 / 3.0 * (1.0 - 1.0 / 64.0)).abs() < 0.02, "{}", area(&coverage));
    // The same contour starting at its control point (last point on the curve) draws the same.
    let rotated: Contour = vec![hump[1], hump[2], hump[0]];
    assert_eq!(rasterize(&[rotated]).unwrap(), coverage);
    // All control points: eight around a circle of radius 10 imply the on-curve midpoints.
    let circle: Contour = (0..8)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4;
            let reach = 10.0 / std::f32::consts::FRAC_PI_8.cos();
            Point { x: 20.0 + reach * angle.cos(), y: 20.0 + reach * angle.sin(), on_curve: false }
        })
        .collect();
    let disc = area(&rasterize(&[circle]).unwrap());
    assert!((disc / (std::f32::consts::PI * 100.0) - 1.0).abs() < 0.01, "{disc}");
}

#[test]
fn a_deep_curve_is_split_into_many_lines() {
    let mut accumulator = Accumulator { width: 200, height: 200, cells: vec![0.0; 200 * 200] };
    accumulator.quad((0.0, 0.0), (100.0, 199.0), (199.0, 0.0));
    accumulator.line((199.0, 0.0), (0.0, 0.0));
    let alpha = accumulator.finish();
    // Under a parabola of height 99.5 over 199 px: 2/3 · 199 · 99.5 ≈ 13200.3 px; its 64 chords
    // (the most allowed) get within 0.03% of it.
    let total: f32 = alpha.iter().map(|&a| f32::from(a)).sum::<f32>() / 255.0;
    assert!((total / 13_200.3 - 1.0).abs() < 0.001, "{total}");
}

#[test]
fn nothing_to_draw_is_none_or_empty() {
    assert_eq!(rasterize(&[]), None);
    assert_eq!(rasterize(&[Vec::new()]), None);
    let dot = rasterize(&[polygon(&[(1.5, 1.5)])]).unwrap();
    assert_eq!(area(&dot), 0.0, "a single point has no area");
    let flat = rasterize(&[polygon(&[(0.0, 1.0), (5.0, 1.0)])]).unwrap();
    assert_eq!(area(&flat), 0.0, "a flat outline has no area");
    let huge = polygon(&[(0.0, 0.0), (5000.0, 0.0), (5000.0, 10.0)]);
    assert_eq!(rasterize(&[huge]), None);
}

#[test]
fn out_of_range_cells_are_ignored() {
    let mut accumulator = Accumulator { width: 2, height: 1, cells: vec![0.0; 2] };
    accumulator.add(5, 1.0);
    accumulator.add(1, 0.25);
    assert_eq!(accumulator.cells, [0.0, 0.25]);
    assert_eq!(accumulator.finish(), [0, 64]);
}
