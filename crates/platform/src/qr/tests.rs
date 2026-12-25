//! Codes checked module for module against Python's `qrcode` 7.4.2: a full
//! version 1 matrix, and the CRC-32 of the row-major `1`/`0` text of every
//! mask for five codes that cover one and many blocks, short and long
//! blocks, both count widths, the version bits and all four levels.

use super::*;

fn bits(qr: &QrCode) -> String {
    (0..qr.size())
        .flat_map(|y| (0..qr.size()).map(move |x| (x, y)))
        .map(|(x, y)| if qr.dark(x, y) { '1' } else { '0' })
        .collect()
}

fn digests(data: &[u8], ecc: Ecc) -> (usize, Vec<u32>) {
    let codes: Vec<QrCode> = (0..8).map(|m| QrCode::encode_masked(data, ecc, Some(m)).unwrap()).collect();
    (codes[0].version(), codes.iter().map(|q| crate::png::crc32(bits(q).as_bytes())).collect())
}

const V1_MASK2: [&str; 21] = [
    "#######...#...#######",
    "#.....#...###.#.....#",
    "#.###.#.###...#.###.#",
    "#.###.#.#..#..#.###.#",
    "#.###.#.##..#.#.###.#",
    "#.....#.#.##..#.....#",
    "#######.#.#.#.#######",
    "........##...........",
    "#.#####..#.#..#####..",
    ".#..#..##..#####.####",
    "##.####.##..#.##.###.",
    "#.........##########.",
    "###..###..#.#...#..##",
    "........###.#..###..#",
    "#######..###.#....##.",
    "#.....#.#.#....######",
    "#.###.#.####.#.#...#.",
    "#.###.#.##.####.###..",
    "#.###.#.#...#.#..##..",
    "#.....#..#.####..##..",
    "#######.##..#..#...#.",
];

#[test]
fn a_version_1_code_matches_python_module_for_module() {
    let qr = QrCode::encode_masked(b"mulearn", Ecc::Medium, Some(2)).unwrap();
    assert_eq!((qr.version(), qr.size(), qr.mask()), (1, 21, 2));
    for (y, row) in V1_MASK2.iter().enumerate() {
        let drawn: String = (0..21).map(|x| if qr.dark(x, y) { '#' } else { '.' }).collect();
        assert_eq!(&drawn, row, "row {y}");
    }
}

#[test]
fn every_mask_of_five_codes_matches_python() {
    let wide: Vec<u8> = (32..127).chain(32..87).collect();
    let cases: [(&[u8], Ecc, usize, [u32; 8]); 5] = [
        (
            b"https://app.mulearn.org/profile/a@mulearn",
            Ecc::Medium,
            3,
            [0x9e89_ddb8, 0xc5bd_16a7, 0x0a8c_dd5b, 0x7aa9_55ae, 0x9828_10a3, 0x69b2_fc3a, 0x9714_059d, 0x15f3_f77a],
        ),
        (
            &wide,
            Ecc::Medium,
            8,
            [0x49d0_a4ac, 0xd462_cdc4, 0xaf49_dfcc, 0x0653_78f3, 0xd017_9ba9, 0xcf1d_5342, 0x5778_6645, 0xad0f_ecc3],
        ),
        (
            &b"mulearn-".repeat(40)[..300],
            Ecc::Low,
            11,
            [0xc131_852b, 0xa3ef_4750, 0xd39b_e0fd, 0x25f7_bb2e, 0xfa07_34fa, 0xa8ba_75a1, 0xf50d_8fbe, 0x60cd_fea6],
        ),
        (
            &[b'x'; 200],
            Ecc::High,
            15,
            [0x1c25_d039, 0x545b_9d7d, 0x409a_cac3, 0xc488_c804, 0x4dd2_26b5, 0x654d_535f, 0xdecd_cb2e, 0x3951_55d2],
        ),
        (
            &b"0123456789abcdef".repeat(4),
            Ecc::Quartile,
            6,
            [0x5f32_b402, 0x86d2_2cb4, 0x7679_40c9, 0xf76d_97ec, 0x6845_6bc0, 0xa50b_110d, 0x24f9_feb9, 0xaa53_d94b],
        ),
    ];
    for (data, ecc, version, want) in cases {
        assert_eq!(digests(data, ecc), (version, want.to_vec()), "{ecc:?}, {} bytes", data.len());
    }
}

#[test]
fn the_chosen_mask_has_the_lowest_penalty() {
    let data = b"https://app.mulearn.org/profile/a@mulearn";
    let best = QrCode::encode(data, Ecc::Medium).unwrap();
    let score = |m: u8| {
        let q = QrCode::encode_masked(data, Ecc::Medium, Some(m)).unwrap();
        draw::penalty(&q.modules, q.size)
    };
    let lowest = (0..8).map(score).min().unwrap();
    assert_eq!(score(best.mask()), lowest);
    assert_eq!(best, QrCode::encode_masked(data, Ecc::Medium, Some(best.mask())).unwrap());
    // Python's qrcode scores masks its own way and picks 5 here; any mask
    // reads, and this one is the standard's choice.
    assert_eq!(best.mask(), 2);
}

#[test]
fn the_penalty_counts_runs_blocks_finder_shapes_and_balance() {
    // All light, 21 x 21: each of 42 lines is one run of 21 (3 + 16), 400
    // 2 x 2 blocks (3 each), and the balance is 9 steps of 5 % off (10).
    assert_eq!(draw::penalty(&[false; 441], 21), 42 * 19 + 400 * 3 + 9 * 10);
    // One finder-shaped row (1:1:3:1:1 with 4 light on both sides) on a
    // 15-wide grid scores two N3 hits (one per side) over the same row with
    // its gap filled; the filled run's N1 (+3) is the column's split (-3).
    let row = "....#.###.#....";
    let mut with: Vec<bool> = vec![false; 225];
    for (x, c) in row.chars().enumerate() {
        with[7 * 15 + x] = c == '#';
    }
    let mut plain = with.clone();
    plain[7 * 15 + 5] = true;
    assert_eq!(draw::penalty(&with, 15) - draw::penalty(&plain, 15), 2 * 40);
}

#[test]
fn the_smallest_version_that_holds_the_data_is_used() {
    let fits = |n: usize, ecc: Ecc| QrCode::encode(&vec![b'a'; n], ecc).map(|q| q.version());
    assert_eq!((fits(14, Ecc::Medium), fits(15, Ecc::Medium)), (Ok(1), Ok(2)));
    assert_eq!(fits(2953, Ecc::Low), Ok(40));
    assert_eq!(fits(2954, Ecc::Low), Err(TooLong));
    assert_eq!((fits(1273, Ecc::High), fits(1274, Ecc::High)), (Ok(40), Err(TooLong)));
}

#[test]
fn the_png_draws_each_module_scale_times_inside_the_border() {
    let qr = QrCode::encode(b"x", Ecc::Low).unwrap();
    let png = qr.png(2, 1);
    let side = u32::from_be_bytes(png[16..20].try_into().unwrap());
    assert_eq!(side as usize, (21 + 2) * 2);
    let other = QrCode::encode(b"y", Ecc::Low).unwrap().png(2, 1);
    assert_ne!(png, other, "the pixels follow the modules");
}

#[test]
fn gf_and_rs_follow_the_standard() {
    assert_eq!((gf_mul(0x02, 0x80), gf_mul(0x53, 0xCA), gf_mul(7, 1), gf_mul(0, 9)), (0x1D, 0x8F, 7, 0));
    assert_eq!(rs_divisor(2), vec![0x03, 0x02]);
    let msg = [0x40, 0xD2, 0x75, 0x47, 0x76, 0x17, 0x32, 0x06, 0x27, 0x26, 0x96, 0xC6, 0xC6, 0x96, 0x70, 0xEC];
    assert_eq!(rs_remainder(&msg, &rs_divisor(10)), vec![0xBC, 0x2A, 0x90, 0x13, 0x6B, 0xAF, 0xEF, 0xFD, 0x4B, 0xE0]);
}
