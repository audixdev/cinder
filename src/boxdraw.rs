//! Lines, blocks, braille and powerline symbols, drawn to fit the cell exactly.
//! Glyphs from a font leave gaps between cells, which shows in borders.

/// Weights of the arms of U+2500 to U+257F: up, right, down, left. 0 is none,
/// 1 light, 2 heavy and 3 double. Dashes, arcs and diagonals are left blank.
const ARMS: &str = "\
0101 0202 1010 2020 .... .... .... .... .... .... .... .... 0110 0210 0120 0220 \
0011 0012 0021 0022 1100 1200 2100 2200 1001 1002 2001 2002 1110 1210 2110 1120 \
2120 2210 1220 2220 1011 1012 2011 1021 2021 2012 1022 2022 0111 0112 0211 0212 \
0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 1111 1112 1211 1212 \
2111 1121 2121 2112 2211 1122 1221 2212 1222 2122 2221 2222 .... .... .... .... \
0303 3030 0310 0130 0330 0013 0031 0033 1300 3100 3300 1003 3001 3003 1310 3130 \
3330 1013 3031 3033 0313 0131 0333 1303 3101 3303 1313 3131 3333 .... .... .... \
.... .... .... .... 0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010 ";

/// A coverage mask of one cell.
struct Canvas {
    w: i32,
    h: i32,
    data: Vec<u8>,
}

impl Canvas {
    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.shade(x0, y0, x1, y1, 255);
    }

    fn shade(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, value: u8) {
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                self.data[(y * self.w + x) as usize] = value;
            }
        }
    }

    /// Fills by a function giving the coverage at the centre of each pixel.
    fn paint(&mut self, coverage: impl Fn(f32, f32) -> f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let c = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
                let pixel = &mut self.data[(y * self.w + x) as usize];
                *pixel = (*pixel).max((c * 255.0).round() as u8);
            }
        }
    }
}

/// Draws a character into a `w` by `h` mask, or returns `None` if it is not one
/// of ours. `t` is the thickness of a light line.
pub fn draw(c: char, w: i32, h: i32, t: i32) -> Option<Vec<u8>> {
    let mut canvas = Canvas {
        w,
        h,
        data: vec![0; (w * h) as usize],
    };
    match c as u32 {
        code @ 0x2500..=0x257f => lines(&mut canvas, code, t),
        code @ 0x2580..=0x259f => blocks(&mut canvas, code),
        code @ 0x2800..=0x28ff => braille(&mut canvas, code - 0x2800),
        code @ 0xe0b0..=0xe0b7 => powerline(&mut canvas, code, t),
        _ => return None,
    }
    Some(canvas.data)
}

pub fn covers(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}' | '\u{e0b0}'..='\u{e0b7}')
}

fn lines(canvas: &mut Canvas, code: u32, t: i32) {
    let (w, h) = (canvas.w, canvas.h);
    let index = (code - 0x2500) as usize;
    let (cx, cy) = (
        ((w - t) / 2) as f32 + t as f32 / 2.0,
        ((h - t) / 2) as f32 + t as f32 / 2.0,
    );
    let near = |distance: f32| t as f32 / 2.0 + 0.5 - distance;
    match code {
        0x2504..=0x250b | 0x254c..=0x254f => {
            let count = match code {
                0x2504..=0x2507 => 3,
                0x2508..=0x250b => 4,
                _ => 2,
            };
            let thick = if code % 2 == 1 { 2 * t } else { t };
            let vertical = code & 2 != 0;
            let length = if vertical { h } else { w };
            for i in 0..count {
                let (from, to) = (i * length / count, (i + 1) * length / count);
                let gap = ((to - from) / 3).max(1);
                let (from, to) = (from + gap / 2, to - (gap - gap / 2));
                if vertical {
                    let x = (w - thick) / 2;
                    canvas.rect(x, from, x + thick, to);
                } else {
                    let y = (h - thick) / 2;
                    canvas.rect(from, y, to, y + thick);
                }
            }
        }
        0x256d..=0x2570 => {
            // Mirrored so that the arc always runs from below to the right.
            let sx = if matches!(code, 0x256d | 0x2570) {
                1.0
            } else {
                -1.0
            };
            let sy = if matches!(code, 0x256d | 0x256e) {
                1.0
            } else {
                -1.0
            };
            let r = w.min(h) as f32 / 2.0;
            canvas.paint(|x, y| {
                let (dx, dy) = ((x - cx) * sx, (y - cy) * sy);
                near(if dx >= r {
                    dy.abs()
                } else if dy >= r {
                    dx.abs()
                } else {
                    ((dx - r).hypot(dy - r) - r).abs()
                })
            });
        }
        0x2571..=0x2573 => {
            let (fw, fh) = (w as f32, h as f32);
            let length = fw.hypot(fh);
            if code != 0x2572 {
                canvas.paint(|x, y| near((fh * x + fw * y - fw * fh).abs() / length));
            }
            if code != 0x2571 {
                canvas.paint(|x, y| near((fh * x - fw * y).abs() / length));
            }
        }
        _ => {
            let arms = ARMS.as_bytes()[index * 5..index * 5 + 4]
                .iter()
                .map(|b| b - b'0');
            let arms: Vec<u8> = arms.collect();
            for side in 0..4 {
                arm(canvas, [arms[0], arms[1], arms[2], arms[3]], side, t);
            }
        }
    }
}

/// Draws one arm of a line character, from the edge of the cell to where it
/// meets the others.
fn arm(canvas: &mut Canvas, arms: [u8; 4], side: usize, t: i32) {
    let weight = arms[side];
    if weight == 0 {
        return;
    }
    let vertical = side.is_multiple_of(2);
    let opposite = arms[(side + 2) % 4];
    // The arms on the low (left or top) and high side of this one.
    let sides = if vertical {
        (arms[3], arms[1])
    } else {
        (arms[0], arms[2])
    };
    let (along, across) = if vertical {
        (canvas.h, canvas.w)
    } else {
        (canvas.w, canvas.h)
    };
    let from_start = matches!(side, 0 | 3);
    let thickness = |weight: u8| if weight == 2 { 2 * t } else { t };

    // Ends of the arm: past the middle by enough to cover a crossing line, or
    // up to the nearer or the farther stroke of a double one.
    let middle = (along - t) / 2;
    let past = |weight: u8| {
        let thick = thickness(weight);
        let start = (along - thick) / 2;
        if from_start { start + thick } else { start }
    };
    let nearer = if from_start { middle } else { middle + t };
    let farther = if from_start {
        middle + 2 * t
    } else {
        middle - t
    };

    let mut stroke = |offset: i32, thick: i32, end: i32| {
        let a = (across - thick) / 2 + offset;
        let (from, to) = if from_start { (0, end) } else { (end, along) };
        if vertical {
            canvas.rect(a, from, a + thick, to);
        } else {
            canvas.rect(from, a, to, a + thick);
        }
    };
    if weight == 3 {
        for (offset, own, other) in [(-t, sides.0, sides.1), (t, sides.1, sides.0)] {
            let end = match (own, other) {
                (3, _) => nearer,
                (0, 3) => farther,
                (0, other) => past(other),
                (own, _) => past(own),
            };
            stroke(offset, t, end);
        }
    } else {
        let end = match sides {
            (3, 3) => nearer,
            (3, _) | (_, 3) if opposite == 0 => farther,
            (a, b) => past(if a == 2 || b == 2 { 2 } else { 1 }),
        };
        stroke(0, thickness(weight), end);
    }
}

fn blocks(canvas: &mut Canvas, code: u32) {
    let (w, h) = (canvas.w, canvas.h);
    let part = |n: u32, total: i32| (n as i32 * total + 4) / 8;
    match code {
        0x2580 => canvas.rect(0, 0, w, h / 2),
        0x2581..=0x2588 => canvas.rect(0, h - part(code - 0x2580, h), w, h),
        0x2589..=0x258f => canvas.rect(0, 0, part(0x2590 - code, w), h),
        0x2590 => canvas.rect(w / 2, 0, w, h),
        0x2591..=0x2593 => canvas.shade(0, 0, w, h, (code - 0x2590) as u8 * 64),
        0x2594 => canvas.rect(0, 0, w, part(1, h)),
        0x2595 => canvas.rect(w - part(1, w), 0, w, h),
        _ => {
            // Quadrants as bits: upper left, upper right, lower left, lower right.
            const QUADRANTS: [u8; 10] = [
                0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111,
            ];
            let bits = QUADRANTS[(code - 0x2596) as usize];
            for (bit, x0, y0, x1, y1) in [
                (8, 0, 0, w / 2, h / 2),
                (4, w / 2, 0, w, h / 2),
                (2, 0, h / 2, w / 2, h),
                (1, w / 2, h / 2, w, h),
            ] {
                if bits & bit != 0 {
                    canvas.rect(x0, y0, x1, y1);
                }
            }
        }
    }
}

fn braille(canvas: &mut Canvas, bits: u32) {
    const DOTS: [(i32, i32); 8] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 0),
        (1, 1),
        (1, 2),
        (0, 3),
        (1, 3),
    ];
    let (w, h) = (canvas.w, canvas.h);
    let size = (w / 4).min(h / 8).max(1);
    for (bit, (col, row)) in DOTS.into_iter().enumerate() {
        if bits & 1 << bit != 0 {
            let x = (2 * col + 1) * w / 4 - size / 2;
            let y = (2 * row + 1) * h / 8 - size / 2;
            canvas.rect(x, y, x + size, y + size);
        }
    }
}

fn powerline(canvas: &mut Canvas, code: u32, t: i32) {
    let (w, h) = (canvas.w as f32, canvas.h as f32);
    let t = t as f32;
    // The second pair of each shape is the mirror image of the first.
    let mirrored = code & 2 != 0;
    let outline = code & 1 != 0;
    let round = code >= 0xe0b4;
    canvas.paint(|x, y| {
        let x = if mirrored { w - x } else { x };
        let dy = (y - h / 2.0).abs() / (h / 2.0);
        // Distance inside the edge of the shape, in pixels.
        let inside = if round {
            let reach = (x / w).hypot(dy);
            (1.0 - reach) * w.min(h / 2.0)
        } else {
            let slope = w / (h / 2.0);
            (w * (1.0 - dy) - x) / (1.0 + slope * slope).sqrt()
        };
        if outline {
            t / 2.0 + 0.5 - (inside - t / 2.0).abs()
        } else {
            inside + 0.5
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: i32 = 10;
    const H: i32 = 20;

    /// Rows and columns touched along each edge: up, right, down, left.
    fn edges(c: char) -> [bool; 4] {
        let data = draw(c, W, H, 1).unwrap();
        let at = |x: i32, y: i32| data[(y * W + x) as usize] > 100;
        [
            (0..W).any(|x| at(x, 0)),
            (0..H).any(|y| at(W - 1, y)),
            (0..W).any(|x| at(x, H - 1)),
            (0..H).any(|y| at(0, y)),
        ]
    }

    #[test]
    fn lines_reach_exactly_the_edges_they_should() {
        for (i, arms) in ARMS.split_whitespace().enumerate() {
            let c = char::from_u32(0x2500 + i as u32).unwrap();
            assert!(covers(c));
            if arms != "...." {
                let expected: Vec<bool> = arms.chars().map(|a| a != '0').collect();
                assert_eq!(edges(c).to_vec(), expected, "{c}");
            }
        }
        assert_eq!(edges('╭'), [false, true, true, false]);
        assert_eq!(edges('╯'), [true, false, false, true]);
    }

    #[test]
    fn double_corners_are_hollow() {
        // ╔ has an outer corner at (3, 8) and an inner one at (5, 10).
        let data = draw('╔', W, H, 1).unwrap();
        let at = |x: i32, y: i32| data[(y * W + x) as usize] == 255;
        assert!(at(3, 8) && at(5, 10));
        assert!(!at(4, 9) && !at(6, 9) && !at(4, 12) && !at(5, 9));
    }

    #[test]
    fn blocks_fill_their_share() {
        let filled = |c| {
            draw(c, 8, 16, 1)
                .unwrap()
                .iter()
                .filter(|v| **v == 255)
                .count()
        };
        assert_eq!(filled('█'), 128);
        assert_eq!(filled('▄'), 64);
        assert_eq!(filled('▌'), 64);
        assert_eq!(filled('▁'), 16);
        assert_eq!(filled('▟'), 96);
        assert_eq!(filled('⣿'), 8 * 4);
        assert_eq!(filled('⠀'), 0);
    }

    #[test]
    fn works_at_any_size() {
        for (w, h, t) in [(1, 1, 1), (3, 5, 1), (40, 90, 5)] {
            for c in ('\u{2500}'..='\u{e0b7}').filter(|c| covers(*c)) {
                assert_eq!(draw(c, w, h, t).unwrap().len(), (w * h) as usize);
            }
        }
    }
}
