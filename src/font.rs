//! Modeam's own 5x7 block lettering.

use image::{Rgba, RgbaImage};

const GLYPHS: &[(char, [u8; 7])] = &[
    ('A', [14, 17, 17, 31, 17, 17, 17]), ('B', [30, 17, 17, 30, 17, 17, 30]), ('C', [15, 16, 16, 16, 16, 16, 15]),
    ('D', [30, 17, 17, 17, 17, 17, 30]), ('E', [31, 16, 16, 30, 16, 16, 31]), ('F', [31, 16, 16, 30, 16, 16, 16]),
    ('G', [15, 16, 16, 19, 17, 17, 15]), ('H', [17, 17, 17, 31, 17, 17, 17]), ('I', [31, 4, 4, 4, 4, 4, 31]),
    ('J', [7, 2, 2, 2, 2, 18, 12]), ('K', [17, 18, 20, 24, 20, 18, 17]), ('L', [16, 16, 16, 16, 16, 16, 31]),
    ('M', [17, 27, 21, 21, 17, 17, 17]), ('N', [17, 25, 21, 19, 17, 17, 17]), ('O', [14, 17, 17, 17, 17, 17, 14]),
    ('P', [30, 17, 17, 30, 16, 16, 16]), ('Q', [14, 17, 17, 17, 21, 18, 13]), ('R', [30, 17, 17, 30, 20, 18, 17]),
    ('S', [15, 16, 16, 14, 1, 1, 30]), ('T', [31, 4, 4, 4, 4, 4, 4]), ('U', [17, 17, 17, 17, 17, 17, 14]),
    ('V', [17, 17, 17, 17, 17, 10, 4]), ('W', [17, 17, 17, 21, 21, 27, 17]), ('X', [17, 17, 10, 4, 10, 17, 17]),
    ('Y', [17, 17, 10, 4, 4, 4, 4]), ('Z', [31, 1, 2, 4, 8, 16, 31]), ('0', [14, 17, 19, 21, 25, 17, 14]),
    ('1', [4, 12, 4, 4, 4, 4, 31]), ('2', [30, 1, 1, 14, 16, 16, 31]), ('3', [30, 1, 1, 14, 1, 1, 30]),
    ('4', [17, 17, 17, 31, 1, 1, 1]), ('5', [31, 16, 16, 30, 1, 1, 30]), ('6', [14, 16, 16, 30, 17, 17, 14]),
    ('7', [31, 1, 2, 4, 4, 4, 4]), ('8', [14, 17, 17, 14, 17, 17, 14]), ('9', [14, 17, 17, 15, 1, 1, 14]),
    (' ', [0; 7]), ('-', [0, 0, 0, 14, 0, 0, 0]), ('.', [0, 0, 0, 0, 0, 0, 4]), ('\'', [4, 4, 0, 0, 0, 0, 0]),
    ('!', [4, 4, 4, 4, 4, 0, 4]), ('?', [14, 17, 1, 6, 4, 0, 4]), ('+', [0, 4, 4, 31, 4, 4, 0]),
    ('&', [8, 20, 20, 8, 21, 18, 13]), (':', [0, 4, 0, 0, 0, 4, 0]), ('_', [0, 0, 0, 0, 0, 0, 31]),
    ('(', [2, 4, 8, 8, 8, 4, 2]), (')', [8, 4, 2, 2, 2, 4, 8]), (',', [0, 0, 0, 0, 0, 4, 8]), ('/', [1, 1, 2, 4, 8, 16, 16]),
];

fn glyph(c: char) -> Option<&'static [u8; 7]> {
    GLYPHS.iter().find(|g| g.0 == c.to_ascii_uppercase()).map(|g| &g.1)
}

/// A word laid out on a grid six cells per letter wide and seven high.
#[derive(Clone)]
pub struct Word(Vec<&'static [u8; 7]>);

impl Word {
    /// None if any letter has no block version, such as accents or Japanese.
    pub fn new(s: &str) -> Option<Self> {
        let w: Option<Vec<_>> = s.chars().map(glyph).collect();
        w.filter(|w| !w.is_empty()).map(Self)
    }
    pub fn width(&self) -> usize {
        self.0.len() * 6 - 1
    }
    pub fn at(&self, x: i32, y: i32) -> bool {
        if x < 0 || !(0..7).contains(&y) || x % 6 == 5 {
            return false;
        }
        self.0.get(x as usize / 6).is_some_and(|g| g[y as usize] >> (4 - x % 6) & 1 == 1)
    }
}

/// White lettering with a solid block edge falling down and right. `px` is one cell.
pub fn title(s: &str, px: u32, edge: [u8; 3]) -> Option<RgbaImage> {
    let w = Word::new(s)?;
    let depth = px * 9 / 10;
    let mut img = RgbaImage::new(w.width() as u32 * px + depth, 7 * px + depth);
    let on = |x: i64, y: i64| w.at(x.div_euclid(px as i64) as i32, y.div_euclid(px as i64) as i32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (x, y) = (x as i64, y as i64);
        if on(x, y) {
            *p = Rgba([255; 4]);
        } else if (1..=depth as i64).any(|k| on(x - k, y - k)) {
            *p = Rgba([edge[0], edge[1], edge[2], 255]);
        }
    }
    Some(img)
}
