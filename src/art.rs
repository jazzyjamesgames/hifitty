//! Album covers: choosing colours from them, and drawing them on a 16-colour console.
use crate::theme::{Blocks, SHADES};
use image::{DynamicImage, imageops::FilterType};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};
use ratatui_image::protocol::StatefulProtocol;

type Rgb = [u8; 3];
type Lab = [f32; 3];

/// Slots with a fixed purpose; every other slot is chosen from the cover.
const TEXT: usize = 7;
const ACCENT: usize = 3;
const ERROR: usize = 9;
/// Only the first eight colours can be backgrounds, so the commonest ones go there.
const FREE: [usize; 12] = [1, 2, 4, 5, 6, 8, 10, 11, 12, 13, 14, 15];

#[derive(Clone, Debug, PartialEq)]
pub struct Palette(pub [Rgb; 16]);

pub struct Art {
    pub thumb: String,
    pub img: DynamicImage,
    pub palette: Palette,
    /// Prepared for terminals that show real images.
    pub proto: Option<StatefulProtocol>,
    /// Prepared for the console, at one particular size.
    cells: Option<(u16, u16, Vec<(char, u8, u8)>)>,
}

fn lab([r, g, b]: [f32; 3]) -> Lab {
    let l = |c: f32| {
        let c = (c / 255.0).clamp(0.0, 1.0);
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (l(r), l(g), l(b));
    let l = (0.41222147 * r + 0.53633254 * g + 0.051445995 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
    [
        0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    ]
}

fn rgb([l, a, b]: Lab) -> Rgb {
    let x = (l + 0.39633778 * a + 0.21580376 * b).powi(3);
    let y = (l - 0.105561346 * a - 0.06385417 * b).powi(3);
    let z = (l - 0.08948418 * a - 1.2914855 * b).powi(3);
    let g = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0).round() as u8
    };
    [
        g(4.0767417 * x - 3.3077116 * y + 0.23096994 * z),
        g(-1.268438 * x + 2.6097574 * y - 0.34131938 * z),
        g(-0.0041960863 * x - 0.7034186 * y + 1.7076147 * z),
    ]
}

fn dist(a: Lab, b: Lab) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn floats(c: Rgb) -> [f32; 3] {
    c.map(f32::from)
}

impl Default for Palette {
    /// The Linux console's own colours, with a warmer accent.
    fn default() -> Self {
        Palette([
            [0, 0, 0], [170, 0, 0], [0, 170, 0], [229, 160, 13], [0, 0, 170], [170, 0, 170], [0, 170, 170],
            [170, 170, 170], [85, 85, 85], [255, 85, 85], [85, 255, 85], [255, 255, 85], [85, 85, 255],
            [255, 85, 255], [85, 255, 255], [255, 255, 255],
        ])
    }
}

impl Palette {
    pub fn from_cover(img: &DynamicImage) -> Palette {
        let small = img.resize_exact(48, 48, FilterType::Triangle).to_rgb8();
        let px: Vec<Lab> = small.pixels().map(|p| lab(floats(p.0))).collect();
        let mut p = Palette::default();
        p.0[TEXT] = [200, 200, 200];

        // Start from colours as unlike each other as possible, so small bright details
        // survive, then settle each one into the middle of its neighbourhood.
        let fixed = [lab(floats(p.0[0])), lab(floats(p.0[TEXT]))];
        let mut centres: Vec<Lab> = vec![];
        for _ in FREE {
            let gap = |x: &Lab| {
                fixed.iter().chain(&centres).map(|c| dist(*x, *c)).fold(f32::MAX, f32::min)
            };
            let far = px.iter().max_by(|a, b| gap(a).total_cmp(&gap(b))).unwrap();
            centres.push(*far);
        }
        let mut count = vec![0usize; centres.len()];
        for _ in 0..12 {
            let mut sum = vec![[0f32; 3]; centres.len()];
            count.fill(0);
            for x in &px {
                let i = (0..centres.len())
                    .min_by(|&a, &b| dist(*x, centres[a]).total_cmp(&dist(*x, centres[b])))
                    .unwrap();
                count[i] += 1;
                (0..3).for_each(|k| sum[i][k] += x[k]);
            }
            for (i, c) in centres.iter_mut().enumerate().filter(|(i, _)| count[*i] > 0) {
                *c = sum[i].map(|s| s / count[i] as f32);
            }
        }

        // The accent: vivid, not a stray speck, and light enough to read on black.
        let chroma = |c: &Lab| c[1].hypot(c[2]);
        let best = (0..centres.len())
            .filter(|&i| count[i] > 0)
            .max_by(|&a, &b| {
                let score = |i: usize| chroma(&centres[i]) * (count[i] as f32).powf(0.25);
                score(a).total_cmp(&score(b))
            })
            .map(|i| centres[i]);
        if let Some([l, a, b]) = best {
            p.0[ACCENT] = if chroma(&[l, a, b]) < 0.03 { [225, 225, 225] } else { rgb([l.clamp(0.72, 0.9), a, b]) };
        }

        let mut order: Vec<usize> = (0..centres.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(count[i]));
        for (slot, i) in FREE.into_iter().zip(order) {
            p.0[slot] = rgb(centres[i]);
        }
        p.0[ERROR] = Palette::default().0[ERROR];
        p
    }

    pub fn accent(&self) -> Rgb {
        self.0[ACCENT]
    }

    /// The control sequence that loads these colours into the Linux console.
    pub fn console_sequence(&self) -> String {
        let one = |(i, [r, g, b]): (usize, &Rgb)| format!("\x1b]P{i:X}{r:02x}{g:02x}{b:02x}");
        self.0.iter().enumerate().map(one).collect()
    }
}

/// Puts the console's standard colours back.
pub const CONSOLE_RESET: &str = "\x1b]R";

impl Art {
    pub fn new(thumb: String, img: DynamicImage, palette: Palette) -> Art {
        Art { thumb, img, palette, proto: None, cells: None }
    }

    /// Draw with block characters. `real` means the console palette is loaded; otherwise the same
    /// colours are given directly, which previews the console look in a terminal emulator.
    pub fn draw_console(&mut self, area: Rect, buf: &mut Buffer, real: bool, blocks: Blocks) {
        if self.cells.as_ref().is_none_or(|c| (c.0, c.1) != (area.width, area.height)) {
            let cells = match blocks {
                Blocks::Half => half_blocks(&self.img, &self.palette, area),
                Blocks::Shades(has) => shades(&self.img, &self.palette, area, has),
            };
            self.cells = Some((area.width, area.height, cells));
        }
        let p = &self.palette.0;
        let color = |i: u8| {
            let [r, g, b] = p[i as usize];
            if real { Color::Indexed(i) } else { Color::Rgb(r, g, b) }
        };
        let cells = &self.cells.as_ref().unwrap().2;
        for (at, &(c, fg, bg)) in area.positions().zip(cells) {
            if let Some(cell) = buf.cell_mut(at) {
                cell.set_char(c).set_style(Style::new().fg(color(fg)).bg(color(bg)));
            }
        }
    }

    /// Shades of plain characters, for terminals with neither colour nor blocks.
    pub fn draw_ascii(&self, area: Rect, buf: &mut Buffer) {
        const RAMP: &[u8] = b" .:-=+*#%@";
        let small = self.img.resize_exact(area.width.into(), area.height.into(), FilterType::Triangle).to_luma8();
        for (at, p) in area.positions().zip(small.pixels()) {
            if let Some(cell) = buf.cell_mut(at) {
                cell.set_char(RAMP[p.0[0] as usize * RAMP.len() / 256] as char);
            }
        }
    }
}

/// Each cell shows two pixels, one as the character's colour and one as its background.
/// What a cell gets wrong is passed on to its neighbours, which smooths out gradients.
fn half_blocks(img: &DynamicImage, p: &Palette, area: Rect) -> Vec<(char, u8, u8)> {
    let (w, h) = (area.width as usize, area.height as usize * 2);
    let small = img.resize_exact(w as u32, h as u32, FilterType::Triangle).to_rgb8();
    let mut px: Vec<[f32; 3]> = small.pixels().map(|p| floats(p.0)).collect();
    let labs = p.0.map(|c| lab(floats(c)));
    let mut out = Vec::with_capacity(w * h / 2);
    for y in (0..h).step_by(2) {
        for x in 0..w {
            let at = [y * w + x, (y + 1) * w + x];
            let d = at.map(|i| {
                let l = lab(px[i]);
                let mut d = labs.map(|c| dist(l, c));
                // These belong to the text around the cover and only fit it by accident.
                d[ERROR] = f32::MAX;
                d[TEXT] += 0.01;
                d
            });
            let (mut best, mut pick) = (f32::MAX, (0, 0));
            for (t, dt) in d[0].iter().enumerate() {
                for (b, db) in d[1].iter().enumerate() {
                    if (t < 8 || b < 8) && dt + db < best && t != ERROR && b != ERROR {
                        (best, pick) = (dt + db, (t, b));
                    }
                }
            }
            for (i, (row, c)) in at.into_iter().zip([(y, pick.0), (y + 1, pick.1)]) {
                let want = px[i].map(|v| v.clamp(0.0, 255.0));
                let err: [f32; 3] = std::array::from_fn(|k| (want[k] - p.0[c][k] as f32) * 0.7);
                let mut give = |dx: isize, dy: usize, part: f32| {
                    let (nx, ny) = (x as isize + dx, row + dy);
                    if nx >= 0 && (nx as usize) < w && ny < h {
                        (0..3).for_each(|k| px[ny * w + nx as usize][k] += err[k] * part / 16.0);
                    }
                };
                give(1, 0, 7.0);
                // The pixel below the upper one is already decided, so skip over it.
                let down = if row == y { 2 } else { 1 };
                give(-1, down, 3.0);
                give(0, down, 5.0);
                give(1, down, 1.0);
            }
            let (t, b) = (pick.0 as u8, pick.1 as u8);
            out.push(if t == b && t < 8 {
                (' ', TEXT as u8, t)
            } else if b < 8 {
                ('▀', t, b)
            } else {
                ('▄', b, t)
            });
        }
    }
    out
}

/// For fonts without half blocks: each cell is one pixel, a plain colour or a mix of two.
fn shades(img: &DynamicImage, p: &Palette, area: Rect, has: [bool; 4]) -> Vec<(char, u8, u8)> {
    let (w, h) = (area.width as usize, area.height as usize);
    let small = img.resize_exact(w as u32, h as u32, FilterType::Triangle).to_rgb8();
    let mut px: Vec<[f32; 3]> = small.pixels().map(|p| floats(p.0)).collect();
    let labs = p.0.map(|c| lab(floats(c)));

    // Everything a cell can look like: how it is drawn, its overall colour, and how grainy it is.
    let mut looks = vec![];
    for bg in 0..8 {
        looks.push(((' ', TEXT as u8, bg as u8), floats(p.0[bg]), 0.0));
    }
    for (c, part) in SHADES.into_iter().zip([0.25f32, 0.5, 0.75, 1.0]).zip(has).filter(|x| x.1).map(|x| x.0) {
        for fg in (0..16).filter(|&f| f != ERROR) {
            for bg in 0..if part == 1.0 { 1 } else { 8 } {
                // Light from neighbouring dots adds up, so mix light rather than numbers.
                let mix = std::array::from_fn(|k| {
                    let light = |i: usize| (p.0[i][k] as f32).powf(2.2);
                    (light(fg) * part + light(bg) * (1.0 - part)).powf(1.0 / 2.2)
                });
                let grain = if part == 1.0 { 0.0 } else { dist(labs[fg], labs[bg]) * 0.04 };
                looks.push(((c, fg as u8, bg as u8), mix, grain));
            }
        }
    }
    let looks: Vec<_> = looks.into_iter().map(|(cell, c, grain)| (cell, c, lab(c), grain)).collect();

    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let want = px[y * w + x].map(|v| v.clamp(0.0, 255.0));
            let l = lab(want);
            let score = |i: &(_, _, Lab, f32)| dist(l, i.2) + i.3;
            let best = looks.iter().min_by(|a, b| score(a).total_cmp(&score(b))).unwrap();
            for (dx, dy, part) in [(1, 0, 7.0), (-1, 1, 3.0), (0, 1, 5.0), (1, 1, 1.0)] {
                let (nx, ny) = (x as isize + dx, y + dy);
                if nx >= 0 && (nx as usize) < w && ny < h {
                    (0..3).for_each(|k| px[ny * w + nx as usize][k] += (want[k] - best.1[k]) * 0.7 * part / 16.0);
                }
            }
            out.push(best.0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{RgbImage, Rgb as Px};

    fn cover() -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(200, 200, |x, y| {
            if x > 90 && x < 130 && y > 90 && y < 130 { Px([240, 200, 30]) } else { Px([(x / 2) as u8 + 60, 20, (y / 3) as u8]) }
        }))
    }

    #[test]
    fn colour_conversion_round_trips() {
        for c in [[0, 0, 0], [255, 255, 255], [229, 160, 13], [12, 200, 90]] {
            let back = rgb(lab(floats(c)));
            assert!((0..3).all(|k| back[k].abs_diff(c[k]) <= 1), "{c:?} {back:?}");
        }
    }

    #[test]
    fn backgrounds_stay_within_what_the_console_can_show() {
        let p = Palette::from_cover(&cover());
        let cells = half_blocks(&cover(), &p, Rect::new(0, 0, 40, 20));
        assert_eq!(cells.len(), 800);
        assert!(cells.iter().all(|c| c.2 < 8 && c.1 < 16));
    }

    #[test]
    fn shades_use_only_what_the_font_has() {
        let p = Palette::from_cover(&cover());
        for has in [[true, true, false, true], [false; 4], [true; 4]] {
            let cells = shades(&cover(), &p, Rect::new(0, 0, 40, 20), has);
            assert_eq!(cells.len(), 800);
            assert!(cells.iter().all(|c| c.2 < 8 && c.1 < 16));
            assert!(cells.iter().all(|c| c.0 == ' ' || SHADES.iter().zip(has).any(|(s, h)| h && *s == c.0)));
        }
    }

    #[test]
    fn colours_come_from_the_cover() {
        let p = Palette::from_cover(&cover());
        let near = |want: Rgb| p.0.iter().any(|c| (0..3).all(|k| c[k].abs_diff(want[k]) < 20));
        assert!(near([240, 200, 30]), "the small yellow square is missing: {p:?}");
        assert!(lab(floats(p.accent()))[0] > 0.65);
        assert_eq!(p.0[0], [0, 0, 0]);
        let grey = Palette::from_cover(&DynamicImage::new_luma8(50, 50));
        assert_eq!(grey.0[0], [0, 0, 0]);
    }

    #[test]
    fn palette_sequence_is_exact() {
        let s = Palette::default().console_sequence();
        assert_eq!(s.len(), 16 * 10);
        assert!(s.starts_with("\x1b]P0000000\x1b]P1aa0000"));
    }
}
