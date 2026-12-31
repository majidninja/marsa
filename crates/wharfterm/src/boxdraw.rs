//! Box drawing, block elements and braille drawn as shapes filling the cell,
//! so TUI borders and `btop`-style graphs join with no gaps whatever the font.

use std::f32::consts::FRAC_PI_2;

/// One piece of a drawn character, in pixels from the cell's top-left corner.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A filled `[left, top, right, bottom]` rectangle with its opacity
    /// (255 is solid).
    Rect([f32; 4], u8),
    /// A line through the points, this many pixels wide (arcs, diagonals).
    Path(Vec<[f32; 2]>, f32),
    /// A filled convex polygon (Powerline separators).
    Fill(Vec<[f32; 2]>),
}

/// Points of half an ellipse filling the cell, bulging right from the left
/// edge (`right` true) or left from the right edge; clockwise on screen, as
/// egui's filled polygons want.
fn half_ellipse(right: bool, w: f32, h: f32) -> Vec<[f32; 2]> {
    let (x0, sx) = if right { (0.0, w) } else { (w, -w) };
    let mut points: Vec<[f32; 2]> = (0..=16)
        .map(|k| {
            let a = std::f32::consts::PI * k as f32 / 16.0;
            [(x0 + sx * a.sin()).clamp(0.0, w), h / 2.0 - h / 2.0 * a.cos()]
        })
        .collect();
    if !right {
        points.reverse();
    }
    points
}

/// Powerline separators U+E0B0-U+E0BF, drawn so they meet the cells beside
/// them whatever the font (or with no Powerline font at all).
fn powerline(code: u32, w: f32, h: f32) -> Option<Vec<Shape>> {
    let t = light(w);
    let line = |points: Vec<[f32; 2]>| vec![Shape::Path(points, t)];
    let (tl, tr, bl, br, ml, mr) =
        ([0.0, 0.0], [w, 0.0], [0.0, h], [w, h], [0.0, h / 2.0], [w, h / 2.0]);
    Some(match code {
        0xe0b0 => vec![Shape::Fill(vec![tl, mr, bl])],
        0xe0b1 => line(vec![tl, mr, bl]),
        0xe0b2 => vec![Shape::Fill(vec![tr, br, ml])],
        0xe0b3 => line(vec![tr, ml, br]),
        0xe0b4 => vec![Shape::Fill(half_ellipse(true, w, h))],
        0xe0b5 => line(half_ellipse(true, w, h)),
        0xe0b6 => vec![Shape::Fill(half_ellipse(false, w, h))],
        0xe0b7 => line(half_ellipse(false, w, h)),
        0xe0b8 => vec![Shape::Fill(vec![tl, br, bl])],
        0xe0b9 | 0xe0bf => line(vec![tl, br]),
        0xe0ba => vec![Shape::Fill(vec![tr, br, bl])],
        0xe0bb | 0xe0bd => line(vec![tr, bl]),
        0xe0bc => vec![Shape::Fill(vec![tl, tr, bl])],
        0xe0be => vec![Shape::Fill(vec![tl, tr, br])],
        _ => return None,
    })
}

fn solid(rect: [f32; 4]) -> Shape {
    Shape::Rect(rect, 255)
}

/// Arms (up, right, down, left) of U+2500-U+254B; 0 none, 1 light, 2 heavy.
/// `None` marks the dashed lines, drawn by [`dashes`].
const LINES: [Option<[u8; 4]>; 0x4c] = {
    const fn arms(code: u16) -> Option<[u8; 4]> {
        let d = [code / 1000, code / 100 % 10, code / 10 % 10, code % 10];
        Some([d[0] as u8, d[1] as u8, d[2] as u8, d[3] as u8])
    }
    #[rustfmt::skip]
    let table = [
        arms(101), arms(202), arms(1010), arms(2020), None, None, None, None,
        None, None, None, None, arms(110), arms(210), arms(120), arms(220),
        arms(11), arms(12), arms(21), arms(22), arms(1100), arms(1200), arms(2100), arms(2200),
        arms(1001), arms(1002), arms(2001), arms(2002),
        arms(1110), arms(1210), arms(2110), arms(1120), arms(2120), arms(2210), arms(1220), arms(2220),
        arms(1011), arms(1012), arms(2011), arms(1021), arms(2021), arms(2012), arms(1022), arms(2022),
        arms(111), arms(112), arms(211), arms(212), arms(121), arms(122), arms(221), arms(222),
        arms(1101), arms(1102), arms(1201), arms(1202), arms(2101), arms(2102), arms(2201), arms(2202),
        arms(1111), arms(1112), arms(1211), arms(1212), arms(2111), arms(1121), arms(2121), arms(2112),
        arms(2211), arms(1122), arms(1221), arms(2212), arms(1222), arms(2122), arms(2221), arms(2222),
    ];
    table
};

/// Arms (up, right, down, left) of U+2550-U+256C; 1 single, 3 double.
#[rustfmt::skip]
const DOUBLES: [[u8; 4]; 0x1d] = [
    [0, 3, 0, 3], [3, 0, 3, 0], [0, 3, 1, 0], [0, 1, 3, 0], [0, 3, 3, 0], [0, 0, 1, 3],
    [0, 0, 3, 1], [0, 0, 3, 3], [1, 3, 0, 0], [3, 1, 0, 0], [3, 3, 0, 0], [1, 0, 0, 3],
    [3, 0, 0, 1], [3, 0, 0, 3], [1, 3, 1, 0], [3, 1, 3, 0], [3, 3, 3, 0], [1, 0, 1, 3],
    [3, 0, 3, 1], [3, 0, 3, 3], [0, 3, 1, 3], [0, 1, 3, 1], [0, 3, 3, 3], [1, 3, 0, 3],
    [3, 1, 0, 1], [3, 3, 0, 3], [1, 3, 1, 3], [3, 1, 3, 1], [3, 3, 3, 3],
];

/// Arms of the half lines U+2574-U+257F.
const HALF_LINES: [[u8; 4]; 12] = [
    [0, 0, 0, 1],
    [1, 0, 0, 0],
    [0, 1, 0, 0],
    [0, 0, 1, 0],
    [0, 0, 0, 2],
    [2, 0, 0, 0],
    [0, 2, 0, 0],
    [0, 0, 2, 0],
    [0, 2, 0, 1],
    [1, 0, 2, 0],
    [0, 1, 0, 2],
    [2, 0, 1, 0],
];

/// Quadrants of U+2596-U+259F as bits: upper left, upper right, lower
/// left, lower right.
const QUADRANTS: [u8; 10] =
    [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111];

/// Braille dots by bit (dot 1 to dot 8) as (column, row) of a 2 x 4 grid.
const BRAILLE: [(u8, u8); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];

/// The width of a light line in a cell `w` pixels wide.
fn light(w: f32) -> f32 {
    (w / 8.0).round().max(1.0)
}

/// The shapes that draw `c` in a cell of `w` x `h` pixels, or `None` to
/// draw it from the font.
pub fn shapes(c: char, w: f32, h: f32) -> Option<Vec<Shape>> {
    let code = u32::from(c);
    let arms = match code {
        0x2500..=0x254b => LINES[(code - 0x2500) as usize],
        0x2574..=0x257f => Some(HALF_LINES[(code - 0x2574) as usize]),
        _ => None,
    };
    if let Some(arms) = arms {
        return Some(lines(arms, w, h));
    }
    let part = |l: f32, t: f32, r: f32, b: f32| solid([l * w, t * h, r * w, b * h]);
    let eighth = |n: u32| n as f32 / 8.0;
    Some(match code {
        // Dashed lines: (vertical, heavy, dashes) from the code point.
        0x2504..=0x250b => {
            let n = code - 0x2504;
            dashes(n & 2 != 0, n & 1 != 0, if n < 4 { 3 } else { 4 }, w, h)
        }
        0x254c..=0x254f => {
            let n = code - 0x254c;
            dashes(n & 2 != 0, n & 1 != 0, 2, w, h)
        }
        0x2550..=0x256c => doubles(DOUBLES[(code - 0x2550) as usize], w, h),
        // Arcs: which way each goes from the corner, right/left and down/up.
        0x256d => vec![arc(1.0, 1.0, w, h)],
        0x256e => vec![arc(-1.0, 1.0, w, h)],
        0x256f => vec![arc(-1.0, -1.0, w, h)],
        0x2570 => vec![arc(1.0, -1.0, w, h)],
        0x2571 => vec![Shape::Path(vec![[w, 0.0], [0.0, h]], light(w))],
        0x2572 => vec![Shape::Path(vec![[0.0, 0.0], [w, h]], light(w))],
        0x2573 => vec![
            Shape::Path(vec![[w, 0.0], [0.0, h]], light(w)),
            Shape::Path(vec![[0.0, 0.0], [w, h]], light(w)),
        ],
        0x2580 => vec![part(0.0, 0.0, 1.0, 0.5)],
        0x2581..=0x2588 => vec![part(0.0, 1.0 - eighth(code - 0x2580), 1.0, 1.0)],
        0x2589..=0x258f => vec![part(0.0, 0.0, eighth(0x2590 - code), 1.0)],
        0x2590 => vec![part(0.5, 0.0, 1.0, 1.0)],
        0x2591..=0x2593 => vec![Shape::Rect([0.0, 0.0, w, h], 64 * (code - 0x2590) as u8)],
        0x2594 => vec![part(0.0, 0.0, 1.0, 0.125)],
        0x2595 => vec![part(0.875, 0.0, 1.0, 1.0)],
        0x2596..=0x259f => {
            let bits = QUADRANTS[(code - 0x2596) as usize];
            let corners = [(0.0, 0.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)];
            (0..4)
                .filter(|i| bits & (0b1000 >> i) != 0)
                .map(|i| {
                    let (x, y) = corners[i];
                    part(x, y, x + 0.5, y + 0.5)
                })
                .collect()
        }
        0x2800..=0x28ff => {
            let bits = code - 0x2800;
            let side = (w / 4.0).round().max(1.0);
            BRAILLE
                .iter()
                .enumerate()
                .filter(|&(n, _)| bits & (1 << n) != 0)
                .map(|(_, &(col, row))| {
                    let x = ((f32::from(col) * 2.0 + 1.0) * w / 4.0 - side / 2.0).round();
                    let y = ((f32::from(row) * 2.0 + 1.0) * h / 8.0 - side / 2.0).round();
                    solid([x, y, x + side, y + side])
                })
                .collect()
        }
        0xe0b0..=0xe0bf => return powerline(code, w, h),
        _ => return None,
    })
}

/// Lines from the cell's centre to the middle of each edge with an arm.
fn lines(arms: [u8; 4], w: f32, h: f32) -> Vec<Shape> {
    let light = light(w);
    let thick = |weight: u8| if weight == 2 { light * 2.0 } else { light };
    let (cx, cy) = ((w / 2.0).floor(), (h / 2.0).floor());
    // How far past the centre each arm reaches: half the widest crossing line.
    let widest = |a: u8, b: u8| thick(a.max(b)) / 2.0;
    let (across_v, across_h) = (widest(arms[0], arms[2]), widest(arms[1], arms[3]));
    let mut out = Vec::new();
    for (i, &weight) in arms.iter().enumerate() {
        if weight == 0 {
            continue;
        }
        let half = thick(weight) / 2.0;
        let rect = match i {
            0 => [cx - half, 0.0, cx + half, cy + across_h],
            1 => [cx - across_v, cy - half, w, cy + half],
            2 => [cx - half, cy - across_h, cx + half, h],
            _ => [0.0, cy - half, cx + across_v, cy + half],
        };
        out.push(solid(rect.map(|v| v.round())));
    }
    out
}

/// Single and double lines (U+2550-U+256C). A double arm is two light
/// strips one line width either side of the centre; each strip stops where
/// it meets the strips of the arms beside it, so corners and tees close.
fn doubles(arms: [u8; 4], w: f32, h: f32) -> Vec<Shape> {
    let t = light(w);
    let (cx, cy) = ((w / 2.0).floor(), (h / 2.0).floor());
    // How far past the centre a line of this kind reaches, in line widths.
    let extent = |kind: u8| -> f32 {
        match kind {
            3 => 1.5,
            1 => 0.5,
            _ => 0.0,
        }
    };
    let mut out = Vec::new();
    for (i, &kind) in arms.iter().enumerate() {
        if kind == 0 {
            continue;
        }
        // The arms beside this one: up or left of it first, then the other.
        let (before, after) = if i % 2 == 0 { (arms[3], arms[1]) } else { (arms[0], arms[2]) };
        let opposite = arms[(i + 2) % 4];
        let offsets: &[f32] = if kind == 3 { &[-1.0, 1.0] } else { &[0.0] };
        for &o in offsets {
            let stop = if o == 0.0 {
                if opposite != 0 || before == 0 || after == 0 {
                    extent(before).max(extent(after))
                } else if before.max(after) == 3 {
                    -0.5
                } else {
                    0.5
                }
            } else {
                let (near, far) = if o < 0.0 { (before, after) } else { (after, before) };
                match near {
                    3 => -0.5,
                    1 => 0.5,
                    _ if opposite != 0 => 0.0,
                    _ => extent(far),
                }
            };
            let (lo, hi, s) = (o * t - t / 2.0, o * t + t / 2.0, stop * t);
            let rect = match i {
                0 => [cx + lo, 0.0, cx + hi, cy + s],
                1 => [cx - s, cy + lo, w, cy + hi],
                2 => [cx + lo, cy - s, cx + hi, h],
                _ => [0.0, cy + lo, cx + s, cy + hi],
            };
            out.push(solid(rect.map(|v| v.round())));
        }
    }
    out
}

/// `n` dashes along the middle of the cell, light or heavy.
fn dashes(vertical: bool, heavy: bool, n: u32, w: f32, h: f32) -> Vec<Shape> {
    let t = if heavy { light(w) * 2.0 } else { light(w) };
    let (cx, cy) = ((w / 2.0).floor(), (h / 2.0).floor());
    let step = if vertical { h } else { w } / n as f32;
    let gap = (step * 0.4).round().max(1.0);
    (0..n)
        .map(|i| {
            let (a, b) = (i as f32 * step + gap / 2.0, (i + 1) as f32 * step - gap / 2.0);
            let rect = if vertical {
                [cx - t / 2.0, a, cx + t / 2.0, b]
            } else {
                [a, cy - t / 2.0, b, cy + t / 2.0]
            };
            solid(rect.map(|v| v.round()))
        })
        .collect()
}

/// A rounded corner: from the middle of the right (`sx` 1) or left edge to
/// the middle of the bottom (`sy` 1) or top edge, on the light lines' centre.
fn arc(sx: f32, sy: f32, w: f32, h: f32) -> Shape {
    let t = light(w);
    let centre = |c: f32| ((c - t / 2.0).round() + (c + t / 2.0).round()) / 2.0;
    let (px, py) = (centre((w / 2.0).floor()), centre((h / 2.0).floor()));
    let x_edge = if sx > 0.0 { w } else { 0.0 };
    let y_edge = if sy > 0.0 { h } else { 0.0 };
    let r = (x_edge - px).abs().min((y_edge - py).abs());
    let (ax, ay) = (px + sx * r, py + sy * r);
    let mut points = vec![[x_edge, py]];
    for k in 0..=8 {
        let a = FRAC_PI_2 * k as f32 / 8.0;
        points.push([ax - sx * r * a.sin(), ay - sy * r * a.cos()]);
    }
    points.push([px, y_edge]);
    Shape::Path(points, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects(c: char, w: f32, h: f32) -> Vec<[f32; 4]> {
        let shapes = shapes(c, w, h).unwrap();
        shapes
            .into_iter()
            .map(|s| match s {
                Shape::Rect(r, 255) => r,
                other => panic!("{c}: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn lines_reach_the_edges_and_meet() {
        let cross = rects('┼', 8.0, 16.0);
        assert_eq!(cross.len(), 4);
        assert_eq!(cross[0], [4.0, 0.0, 5.0, 9.0]); // up, through the centre
        assert_eq!(cross[1], [4.0, 8.0, 8.0, 9.0]); // right, to the edge
        assert_eq!(rects('─', 8.0, 16.0), [[4.0, 8.0, 8.0, 9.0], [0.0, 8.0, 5.0, 9.0]]);
        assert_eq!(rects('┃', 8.0, 16.0), [[3.0, 0.0, 5.0, 9.0], [3.0, 8.0, 5.0, 16.0]]);
        // Every corner and tee has two to four arms.
        for c in '\u{250c}'..='\u{254b}' {
            let n = rects(c, 9.0, 18.0).len();
            assert!((2..=4).contains(&n), "{c}");
        }
    }

    #[test]
    fn table_matches_unicode_names() {
        assert_eq!(LINES[0x0f], Some([0, 2, 2, 0])); // ┏ heavy down and right
        assert_eq!(LINES[0x1d], Some([1, 2, 1, 0])); // ┝ vertical light, right heavy
        assert_eq!(LINES[0x47], Some([2, 2, 1, 2])); // ╇ down light, others heavy
        assert_eq!(LINES[0x4b], Some([2, 2, 2, 2])); // ╋
        assert_eq!(DOUBLES[0x04], [0, 3, 3, 0]); // ╔
        assert_eq!(DOUBLES[0x0e], [1, 3, 1, 0]); // ╞ vertical single, right double
        assert_eq!(DOUBLES[0x15], [0, 1, 3, 1]); // ╥ down double, horizontal single
        assert_eq!(DOUBLES[0x1c], [3, 3, 3, 3]); // ╬
    }

    #[test]
    fn dashes_split_the_line() {
        // ┄ light triple dash: three pieces in the middle row, gaps between.
        let d = rects('┄', 9.0, 18.0);
        assert_eq!(d.len(), 3);
        assert!(d.iter().all(|r| r[1] == 9.0 && r[3] == 10.0));
        assert!(d[0][2] < d[1][0] && d[1][2] < d[2][0]);
        // ┋ heavy quadruple dash, vertical; ╏ heavy double dash, vertical.
        let v = rects('┋', 8.0, 16.0);
        assert_eq!(v.len(), 4);
        assert!(v.iter().all(|r| r[0] == 3.0 && r[2] == 5.0));
        assert_eq!(rects('╏', 8.0, 16.0).len(), 2);
        assert_eq!(rects('╌', 8.0, 16.0)[0][1], 8.0);
    }

    #[test]
    fn double_lines_close_their_corners() {
        // ═ two full-width strips with a one-pixel gap.
        let line = rects('═', 8.0, 16.0);
        assert_eq!(line.len(), 4);
        assert!(line.contains(&[4.0, 7.0, 8.0, 8.0]) && line.contains(&[4.0, 9.0, 8.0, 10.0]));
        // ╔: the outer strips meet at the outer corner, the inner ones inside.
        let corner = rects('╔', 8.0, 16.0);
        assert!(corner.contains(&[3.0, 7.0, 8.0, 8.0])); // top strip from the outer left
        assert!(corner.contains(&[3.0, 7.0, 4.0, 16.0])); // left strip from the top strip
        assert!(corner.contains(&[5.0, 9.0, 8.0, 10.0])); // inner strip
        assert!(corner.contains(&[5.0, 9.0, 6.0, 16.0]));
        // ╤: the single line stops at the lower strip, the upper one runs through.
        let tee = rects('╤', 8.0, 16.0);
        assert!(tee.contains(&[4.0, 9.0, 5.0, 16.0]));
        assert!(tee.contains(&[4.0, 7.0, 8.0, 8.0]) && tee.contains(&[0.0, 7.0, 4.0, 8.0]));
        for c in '\u{2550}'..='\u{256c}' {
            assert!(rects(c, 8.0, 16.0).len() >= 2, "{c}");
        }
    }

    #[test]
    fn arcs_and_diagonals_are_paths() {
        let arc = shapes('╭', 8.0, 16.0).unwrap();
        let [Shape::Path(points, width)] = arc.as_slice() else { panic!("╭ is one path") };
        assert_eq!(*width, 1.0);
        // From the right edge to the bottom edge, on the light lines' centre.
        assert_eq!(points.first(), Some(&[8.0, 8.5]));
        assert_eq!(points.last(), Some(&[4.5, 16.0]));
        let Some(Shape::Path(up, _)) = shapes('╯', 8.0, 16.0).unwrap().pop() else { panic!() };
        assert_eq!((up[0], up[up.len() - 1]), ([0.0, 8.5], [4.5, 0.0]));
        assert_eq!(shapes('╳', 8.0, 16.0).unwrap().len(), 2);
    }

    #[test]
    fn powerline_separators_fill_the_cell() {
        // The solid arrow spans the cell's full height and points at the right edge.
        let arrow = shapes('\u{e0b0}', 8.0, 16.0).unwrap();
        assert_eq!(arrow, [Shape::Fill(vec![[0.0, 0.0], [8.0, 8.0], [0.0, 16.0]])]);
        let Some(Shape::Fill(round)) = shapes('\u{e0b6}', 8.0, 16.0).unwrap().pop() else {
            panic!("half circle is filled")
        };
        assert_eq!((round[0], round[16]), ([8.0, 16.0], [8.0, 0.0]));
        assert!(round.iter().all(|p| p[0] >= 0.0 && p[0] <= 8.0));
        for c in '\u{e0b0}'..='\u{e0bf}' {
            assert!(!shapes(c, 8.0, 16.0).unwrap().is_empty(), "{c:?}");
        }
        assert_eq!(shapes('\u{e0a0}', 8.0, 16.0), None); // branch icon: from a font
    }

    #[test]
    fn blocks_and_braille_fill_their_part() {
        assert_eq!(rects('█', 8.0, 16.0), [[0.0, 0.0, 8.0, 16.0]]);
        assert_eq!(rects('▄', 8.0, 16.0), [[0.0, 8.0, 8.0, 16.0]]);
        assert_eq!(rects('▏', 8.0, 16.0), [[0.0, 0.0, 1.0, 16.0]]);
        assert_eq!(shapes('▒', 8.0, 16.0).unwrap(), [Shape::Rect([0.0, 0.0, 8.0, 16.0], 128)]);
        assert_eq!(rects('▚', 8.0, 16.0).len(), 2);
        assert_eq!(rects('▟', 8.0, 16.0).len(), 3);
        assert_eq!(shapes('a', 8.0, 16.0), None);
        // Braille: ⠁ is dot 1 (top left), ⢀ dot 8 (bottom right), ⣿ all eight.
        assert_eq!(rects('⠁', 8.0, 16.0), [[1.0, 1.0, 3.0, 3.0]]);
        assert_eq!(rects('⢀', 8.0, 16.0), [[5.0, 13.0, 7.0, 15.0]]);
        assert_eq!(rects('⣿', 8.0, 16.0).len(), 8);
        assert_eq!(rects('\u{2800}', 8.0, 16.0).len(), 0);
    }
}
