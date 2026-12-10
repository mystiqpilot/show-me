//! Focus assist: a sharpness meter for the middle of what the window shows,
//! and peaking, which paints the picture's sharpest edges in a colour (on
//! the GPU, `chain/peaking.wgsl`). Turn the lens until the meter peaks and
//! the colour sits on what should be sharp.
//!
//! Sharpness is Tenengrad: the strength of Sobel edges, here their root
//! mean square, counting only edges above the picture's noise. Its value
//! depends on the scene, so the window shows it against the best seen.

use egui::{Rect, pos2};
use serde::{Deserialize, Serialize};

use crate::decode::Picture;
use crate::i18n::tr;
use crate::zoom::Shown;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    #[default]
    Red,
    Yellow,
    Green,
    Cyan,
    White,
}

impl Colour {
    pub const ALL: [Colour; 5] = [Colour::Red, Colour::Yellow, Colour::Green, Colour::Cyan, Colour::White];

    pub fn rgb(self) -> [f32; 3] {
        match self {
            Colour::Red => [1.0, 0.1, 0.1],
            Colour::Yellow => [1.0, 0.92, 0.0],
            Colour::Green => [0.1, 1.0, 0.2],
            Colour::Cyan => [0.0, 0.9, 1.0],
            Colour::White => [1.0, 1.0, 1.0],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Colour::Red => tr("Red"),
            Colour::Yellow => tr("Yellow"),
            Colour::Green => tr("Green"),
            Colour::Cyan => tr("Cyan"),
            Colour::White => tr("White"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Peaking on the picture and the meter in the window.
    pub on: bool,
    pub colour: Colour,
}

/// The part measured: this share of the width and height of what the
/// window shows, in its middle. Zoom in on something to measure it alone.
pub const REGION: f32 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    /// The picture these were made from.
    pub source: (usize, usize),
    /// Sharpness of the measured part, about 0 to 1000.
    pub sharpness: f32,
    /// Edge strength (a brightness step, 0 to 1) from which peaking paints.
    pub threshold: f32,
}

/// The measured part of the picture, in picture fractions.
pub fn region(shown: Shown) -> Rect {
    let area = match shown {
        Shown::Crop(crop) => crop,
        _ => Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
    };
    Rect::from_center_size(area.center(), area.size() * REGION)
}

fn grey(p: egui::Color32) -> f32 {
    ((77 * p.r() as u32 + 150 * p.g() as u32 + 29 * p.b() as u32 + 128) >> 8) as f32 / 255.0
}

/// Sobel edge strength at (x, y), as a brightness step: a sharp step from
/// black to white is 1. `at` gives the brightness of a pixel.
fn edge(at: impl Fn(usize, usize) -> f32, x: usize, y: usize) -> f32 {
    let gx = (at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1)
        - at(x - 1, y - 1)
        - 2.0 * at(x - 1, y)
        - at(x - 1, y + 1))
        / 4.0;
    let gy = (at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1)
        - at(x - 1, y - 1)
        - 2.0 * at(x, y - 1)
        - at(x + 1, y - 1))
        / 4.0;
    (gx * gx + gy * gy).sqrt()
}

/// Measures `area` (picture fractions) of `picture`; `noise` is the
/// brightness noise as a standard deviation.
pub fn measure(picture: &Picture, area: Rect, noise: f32) -> Option<Stats> {
    let (w, h) = (picture.width, picture.height);
    if w < 8 || h < 8 || picture.pixels.len() < w * h {
        return None;
    }
    let px = |x: usize, y: usize| grey(picture.pixels[y * w + x]);
    let floor = (2.5 * noise).max(0.01);

    let x0 = ((area.min.x * w as f32) as usize).clamp(1, w - 2);
    let x1 = ((area.max.x * w as f32) as usize).clamp(x0 + 1, w - 1);
    let y0 = ((area.min.y * h as f32) as usize).clamp(1, h - 2);
    let y1 = ((area.max.y * h as f32) as usize).clamp(y0 + 1, h - 1);
    // Every pixel of a large part costs too much: at most about 300 000.
    let step = (((x1 - x0) * (y1 - y0)) as f32 / 300_000.0).sqrt().ceil().max(1.0) as usize;
    let (mut sum, mut count) = (0.0f64, 0usize);
    for y in (y0..y1).step_by(step) {
        for x in (x0..x1).step_by(step) {
            let g = edge(px, x, y);
            if g > floor {
                sum += (g * g) as f64;
            }
            count += 1;
        }
    }
    let sharpness = ((sum / count.max(1) as f64).sqrt() * 1000.0) as f32;

    // Peaking paints the strongest edges of the whole picture: about the
    // top few in a thousand, never below the noise or a faint step.
    let mut strengths = Vec::with_capacity((w / 4) * (h / 4));
    // Every fourth pixel, the column shifting from row to row, so that a
    // regular pattern cannot hide all its edges between the samples.
    for (row, y) in (1..h - 1).step_by(4).enumerate() {
        for x in (1 + row % 4..w - 1).step_by(4) {
            strengths.push(edge(px, x, y));
        }
    }
    let top = (strengths.len() * 995 / 1000).min(strengths.len() - 1);
    let (_, strong, _) = strengths.select_nth_unstable_by(top, f32::total_cmp);
    let threshold = (0.35 * *strong).max(3.5 * noise).max(0.08);
    Some(Stats { source: (w, h), sharpness, threshold })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    /// Black and white stripes, softened by a box blur of `blur` pixels.
    fn stripes(blur: usize) -> Picture {
        let (w, h) = (200usize, 120usize);
        let sharp: Vec<f32> = (0..w).map(|x| if (x / 10) % 2 == 0 { 0.0 } else { 255.0 }).collect();
        let row: Vec<u8> = (0..w)
            .map(|x| {
                let (a, b) = (x.saturating_sub(blur), (x + blur).min(w - 1));
                (sharp[a..=b].iter().sum::<f32>() / (b - a + 1) as f32) as u8
            })
            .collect();
        let pixels = (0..w * h).map(|i| Color32::from_gray(row[i % w])).collect();
        Picture { width: w, height: h, pixels }
    }

    #[test]
    fn a_sharper_picture_measures_sharper() {
        let whole = region(Shown::Whole);
        let sharp = measure(&stripes(0), whole, 0.0).unwrap();
        let soft = measure(&stripes(2), whole, 0.0).unwrap();
        let blurred = measure(&stripes(4), whole, 0.0).unwrap();
        assert!(sharp.sharpness > soft.sharpness * 1.2, "{sharp:?} {soft:?}");
        assert!(soft.sharpness > blurred.sharpness, "{soft:?} {blurred:?}");
        // Peaking's threshold follows the strongest edges.
        assert!(sharp.threshold > blurred.threshold);
    }

    #[test]
    fn noise_alone_is_not_sharpness() {
        let mut seed = 3u32;
        let pixels = (0..200 * 120)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                Color32::from_gray(120 + ((seed >> 16) % 5) as u8)
            })
            .collect();
        let noisy = Picture { width: 200, height: 120, pixels };
        let noise = crate::haze::noise(&noisy);
        let stats = measure(&noisy, region(Shown::Whole), noise).unwrap();
        assert!(stats.sharpness < 5.0, "{stats:?}");
    }

    #[test]
    fn the_region_is_the_middle_of_what_is_shown() {
        let whole = region(Shown::Whole);
        assert!((whole.width() - REGION).abs() < 1e-6 && (whole.center().x - 0.5).abs() < 1e-6);
        let crop = Rect::from_min_max(pos2(0.0, 0.0), pos2(0.5, 0.5));
        let zoomed = region(Shown::Crop(crop));
        assert!((zoomed.center() - pos2(0.25, 0.25)).length() < 1e-6);
        assert!((zoomed.width() - 0.5 * REGION).abs() < 1e-6);
    }
}
