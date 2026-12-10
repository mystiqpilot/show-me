//! Anti-haze: the haze veil is taken off first (dark-channel prior), then
//! local contrast is raised on brightness (a CLAHE-style curve per tile),
//! fine detail kept and noise left as it is. One strength for both.
//!
//! The statistics come from a small copy of the picture on the analysis
//! thread (`Estimator`); the window and the stream apply them on the GPU
//! (`chain.rs`), a frame or two later, which slowly changing haze allows.

use serde::{Deserialize, Serialize};

use crate::decode::Picture;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0 (off) to 100.
    pub strength: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { strength: 0.0 }
    }
}

impl Settings {
    pub const PRESETS: [f32; 5] = [0.0, 25.0, 50.0, 75.0, 100.0];

    pub fn on(&self) -> bool {
        self.strength > 0.0
    }

    /// 0.0 to 1.0.
    pub fn amount(&self) -> f32 {
        (self.strength / 100.0).clamp(0.0, 1.0)
    }

    /// The next preset, for the keyboard shortcut; after the strongest, off.
    pub fn next(&self) -> f32 {
        Self::PRESETS.iter().copied().find(|&p| p > self.strength + 0.5).unwrap_or(0.0)
    }
}

/// Tiles across and down for the contrast curves.
pub const TILES: usize = 8;
pub const BINS: usize = 256;
/// The long side of the small copy the statistics come from.
const SMALL: usize = 320;
/// Least transmission: deep haze is not divided out further, or the noise
/// under it would come up with it.
pub const MIN_TRANSMISSION: f32 = 0.25;

/// What the GPU needs for one picture size.
#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    /// The picture these were made from.
    pub source: (usize, usize),
    /// The small copy's size.
    pub width: usize,
    pub height: usize,
    /// Per small pixel: transmission = a * grey + b (a guided filter's
    /// coefficients, so the GPU follows the full picture's edges).
    pub coeff: Vec<[f32; 2]>,
    /// The haze's own colour (the air light), 0 to 1.
    pub air: [f32; 3],
    /// `TILES * TILES` curves of `BINS` values from 0 to 1, row by row.
    pub curves: Vec<f32>,
    /// Brightness noise of the picture, as a standard deviation (0 to 1).
    pub noise: f32,
    pub amount: f32,
}

/// Keeps the statistics steady from frame to frame.
#[derive(Default)]
pub struct Estimator {
    air: Option<[f32; 3]>,
    curves: Vec<f32>,
    noise: Option<f32>,
    source: (usize, usize),
}

impl Estimator {
    pub fn reset(&mut self) {
        *self = Estimator::default();
    }

    pub fn update(&mut self, picture: &Picture, amount: f32) -> Option<Stats> {
        let source = (picture.width, picture.height);
        if source != self.source {
            self.reset();
            self.source = source;
        }
        let small = Small::of(picture)?;
        let (w, h) = (small.width, small.height);
        let radius = (w.max(h) / 40).max(2);

        // The dark channel: per pixel the darkest colour, then the darkest
        // around it. Haze lifts it; a clear picture has dark spots nearly
        // everywhere.
        let darkest: Vec<f32> = small.rgb.iter().map(|p| p[0].min(p[1]).min(p[2])).collect();
        let dark = min_filter(&darkest, w, h, radius);
        let air = blend3(self.air, air_light(&small.rgb, &dark), 0.1);
        self.air = Some(air);

        let omega = 0.9 * amount;
        let scaled: Vec<f32> = small
            .rgb
            .iter()
            .map(|p| (0..3).map(|c| p[c] / air[c]).fold(f32::MAX, f32::min))
            .collect();
        let raw: Vec<f32> = min_filter(&scaled, w, h, radius).iter().map(|d| 1.0 - omega * d).collect();
        let grey: Vec<f32> = small.rgb.iter().map(|p| luma(*p)).collect();
        let coeff = guided(&grey, &raw, w, h, radius * 2, 1e-3);

        // The dehazed small copy's brightness, for the contrast curves.
        let clear: Vec<f32> = small
            .rgb
            .iter()
            .zip(&coeff)
            .zip(&grey)
            .map(|((p, ab), g)| {
                let t = (ab[0] * g + ab[1]).clamp(MIN_TRANSMISSION, 1.0);
                luma([0, 1, 2].map(|c| ((p[c] - air[c]) / t + air[c]).clamp(0.0, 1.0)))
            })
            .collect();
        let curves = curves(&clear, w, h, amount);
        if self.curves.len() == curves.len() {
            for (old, new) in self.curves.iter_mut().zip(&curves) {
                *old += (new - *old) * 0.25;
            }
        } else {
            self.curves = curves;
        }
        let noise = blend(self.noise, noise(picture), 0.2);
        self.noise = Some(noise);

        Some(Stats {
            source,
            width: w,
            height: h,
            coeff,
            air,
            curves: self.curves.clone(),
            noise,
            amount,
        })
    }
}

/// BT.601 brightness.
pub fn luma(p: [f32; 3]) -> f32 {
    0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]
}

fn blend(old: Option<f32>, new: f32, k: f32) -> f32 {
    old.map_or(new, |o| o + (new - o) * k)
}

fn blend3(old: Option<[f32; 3]>, new: [f32; 3], k: f32) -> [f32; 3] {
    old.map_or(new, |o| [0, 1, 2].map(|c| o[c] + (new[c] - o[c]) * k))
}

/// The picture averaged down in whole blocks, colours 0 to 1.
pub struct Small {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[f32; 3]>,
}

impl Small {
    pub fn of(picture: &Picture) -> Option<Small> {
        let factor = picture.width.max(picture.height).div_ceil(SMALL).max(1);
        let (w, h) = (picture.width / factor, picture.height / factor);
        if w < 8 || h < 8 || picture.pixels.len() < picture.width * picture.height {
            return None;
        }
        let mut sums = vec![[0u32; 3]; w];
        let mut rgb = Vec::with_capacity(w * h);
        let scale = 1.0 / (255.0 * (factor * factor) as f32);
        for by in 0..h {
            sums.iter_mut().for_each(|s| *s = [0; 3]);
            for y in by * factor..(by + 1) * factor {
                let row = &picture.pixels[y * picture.width..y * picture.width + w * factor];
                for (x, p) in row.iter().enumerate() {
                    let s = &mut sums[x / factor];
                    s[0] += p.r() as u32;
                    s[1] += p.g() as u32;
                    s[2] += p.b() as u32;
                }
            }
            rgb.extend(sums.iter().map(|s| s.map(|v| v as f32 * scale)));
        }
        Some(Small { width: w, height: h, rgb })
    }
}

/// The darkest value within `radius` (a square), separably.
fn min_filter(values: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let mut across = vec![0.0; values.len()];
    for y in 0..h {
        let row = &values[y * w..(y + 1) * w];
        for x in 0..w {
            let (a, b) = (x.saturating_sub(radius), (x + radius).min(w - 1));
            across[y * w + x] = row[a..=b].iter().copied().fold(f32::MAX, f32::min);
        }
    }
    let mut out = vec![0.0; values.len()];
    for x in 0..w {
        for y in 0..h {
            let (a, b) = (y.saturating_sub(radius), (y + radius).min(h - 1));
            out[y * w + x] = (a..=b).map(|yy| across[yy * w + x]).fold(f32::MAX, f32::min);
        }
    }
    out
}

/// The haze's colour: the mean colour of the thousandth of pixels whose
/// dark channel is brightest (the thickest haze). Kept at half grey or
/// above, so a dark scene without haze is not taken for a dark veil.
fn air_light(rgb: &[[f32; 3]], dark: &[f32]) -> [f32; 3] {
    let mut order: Vec<usize> = (0..dark.len()).collect();
    let take = (dark.len() / 1000).max(1);
    order.select_nth_unstable_by(take - 1, |&a, &b| dark[b].total_cmp(&dark[a]));
    let mut sum = [0.0f32; 3];
    for &i in &order[..take] {
        for c in 0..3 {
            sum[c] += rgb[i][c];
        }
    }
    sum.map(|s| (s / take as f32).clamp(0.5, 1.0))
}

/// Mean over a square of `radius` at every pixel, through a summed table.
fn box_mean(values: &[f64], w: usize, h: usize, radius: usize) -> Vec<f64> {
    let mut table = vec![0.0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0.0;
        for x in 0..w {
            row += values[y * w + x];
            table[(y + 1) * (w + 1) + x + 1] = table[y * (w + 1) + x + 1] + row;
        }
    }
    let mut out = vec![0.0; w * h];
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(radius), (y + radius + 1).min(h));
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(radius), (x + radius + 1).min(w));
            let sum = table[y1 * (w + 1) + x1] - table[y0 * (w + 1) + x1] - table[y1 * (w + 1) + x0]
                + table[y0 * (w + 1) + x0];
            out[y * w + x] = sum / ((y1 - y0) * (x1 - x0)) as f64;
        }
    }
    out
}

/// He's guided filter of `input` along the edges of `guide`, as its
/// smoothed coefficients: output = a * guide + b. Given to the GPU, they
/// let the full picture's own edges shape the transmission.
fn guided(guide: &[f32], input: &[f32], w: usize, h: usize, radius: usize, eps: f64) -> Vec<[f32; 2]> {
    let g: Vec<f64> = guide.iter().map(|&v| v as f64).collect();
    let p: Vec<f64> = input.iter().map(|&v| v as f64).collect();
    let gg: Vec<f64> = g.iter().map(|v| v * v).collect();
    let gp: Vec<f64> = g.iter().zip(&p).map(|(a, b)| a * b).collect();
    let (mg, mp) = (box_mean(&g, w, h, radius), box_mean(&p, w, h, radius));
    let (mgg, mgp) = (box_mean(&gg, w, h, radius), box_mean(&gp, w, h, radius));
    let a: Vec<f64> = (0..w * h).map(|i| (mgp[i] - mg[i] * mp[i]) / (mgg[i] - mg[i] * mg[i] + eps)).collect();
    let b: Vec<f64> = (0..w * h).map(|i| mp[i] - a[i] * mg[i]).collect();
    let (ma, mb) = (box_mean(&a, w, h, radius), box_mean(&b, w, h, radius));
    ma.iter().zip(&mb).map(|(&a, &b)| [a as f32, b as f32]).collect()
}

/// One brightness curve per tile: the tile's histogram, its tall bins cut
/// down (more strength, a higher limit) and the rest spread evenly, summed
/// up, then mixed with the straight line by strength.
fn curves(brightness: &[f32], w: usize, h: usize, amount: f32) -> Vec<f32> {
    let limit = (1.0 + 3.0 * amount) / BINS as f32;
    let share = (1.5 * amount).min(1.0);
    let mut out = Vec::with_capacity(TILES * TILES * BINS);
    let mut hist = [0.0f32; BINS];
    let mut smooth = [0.0f32; BINS];
    for ty in 0..TILES {
        for tx in 0..TILES {
            hist.fill(0.0);
            for y in ty * h / TILES..(ty + 1) * h / TILES {
                for x in tx * w / TILES..(tx + 1) * w / TILES {
                    let bin = (brightness[y * w + x] * 255.0).round().clamp(0.0, 255.0) as usize;
                    hist[bin] += 1.0;
                }
            }
            for b in 0..BINS {
                smooth[b] = 0.25 * hist[b.saturating_sub(1)] + 0.5 * hist[b] + 0.25 * hist[(b + 1).min(BINS - 1)];
            }
            let total: f32 = smooth.iter().sum::<f32>().max(1.0);
            smooth.iter_mut().for_each(|v| *v /= total);
            for _ in 0..2 {
                let mut excess = 0.0;
                for v in smooth.iter_mut().filter(|v| **v > limit) {
                    excess += *v - limit;
                    *v = limit;
                }
                smooth.iter_mut().for_each(|v| *v += excess / BINS as f32);
            }
            let mut sum = 0.0;
            let mut cdf = [0.0f32; BINS];
            for b in 0..BINS {
                sum += smooth[b];
                cdf[b] = sum - smooth[b] / 2.0;
            }
            let (low, span) = (cdf[0], (cdf[BINS - 1] - cdf[0]).max(1e-6));
            for (b, c) in cdf.iter().enumerate() {
                let straight = b as f32 / (BINS - 1) as f32;
                out.push(straight + ((c - low) / span - straight) * share);
            }
        }
    }
    out
}

/// Brightness noise as a standard deviation: the median step between
/// neighbouring pixels on a sparse grid (flat areas dominate it).
pub fn noise(picture: &Picture) -> f32 {
    let (w, h) = (picture.width, picture.height);
    if w < 8 || h < 8 {
        return 0.0;
    }
    let y = |p: egui::Color32| luma([p.r() as f32, p.g() as f32, p.b() as f32]) / 255.0;
    let mut steps = Vec::with_capacity((w / 4) * (h / 4));
    for row in (0..h).step_by(4) {
        let line = &picture.pixels[row * w..(row + 1) * w];
        for x in (0..w - 1).step_by(4) {
            steps.push((y(line[x + 1]) - y(line[x])).abs());
        }
    }
    let mid = steps.len() / 2;
    let (_, median, _) = steps.select_nth_unstable_by(mid, f32::total_cmp);
    // For Gaussian noise the median absolute difference of two samples is
    // 0.954 sigma.
    *median / 0.954
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::tests::hazy_card;

    #[test]
    fn the_air_light_is_the_haze_colour() {
        let stats = Estimator::default().update(&hazy_card(320, 240), 1.0).unwrap();
        // The veil is (170, 180, 190); the brightest bars show through it a little.
        let expected = [170.0 / 255.0, 180.0 / 255.0, 190.0 / 255.0];
        for c in 0..3 {
            assert!((stats.air[c] - expected[c]).abs() < 0.2, "{:?}", stats.air);
        }
        assert!(stats.air[2] > stats.air[0], "{:?}", stats.air);
    }

    /// The card is 60 % veil everywhere (transmission 0.4). The dark
    /// channel gets that right where the scene is dark; a clear dark scene
    /// comes out nearly untouched.
    #[test]
    fn transmission_follows_the_veil() {
        let transmission = |picture: &Picture, x: usize| {
            let stats = Estimator::default().update(picture, 1.0).unwrap();
            let small = Small::of(picture).unwrap();
            let i = (stats.height / 2) * stats.width + x * stats.width / 320;
            stats.coeff[i][0] * luma(small.rgb[i]) + stats.coeff[i][1]
        };
        let hazy = transmission(&hazy_card(320, 240), 20);
        assert!((0.3..0.6).contains(&hazy), "{hazy}");
        let clear = Picture {
            width: 320,
            height: 240,
            // A sky over dark and mid grey stripes.
            pixels: (0..320 * 240)
                .map(|i| match (i / 320 < 40, (i % 320) / 4 % 2 == 0) {
                    (true, _) => egui::Color32::from_gray(250),
                    (false, true) => egui::Color32::from_gray(20),
                    (false, false) => egui::Color32::from_gray(90),
                })
                .collect(),
        };
        let clear = transmission(&clear, 20);
        assert!(clear > 0.85, "{clear}");
    }

    #[test]
    fn curves_rise_and_are_straight_without_strength() {
        let picture = hazy_card(320, 240);
        let none = Estimator::default().update(&picture, 0.0).unwrap();
        for (i, v) in none.curves.iter().enumerate() {
            let straight = (i % BINS) as f32 / (BINS - 1) as f32;
            assert!((v - straight).abs() < 1e-4);
        }
        let full = Estimator::default().update(&picture, 1.0).unwrap();
        assert_eq!(full.curves.len(), TILES * TILES * BINS);
        for curve in full.curves.chunks(BINS) {
            assert!(curve.windows(2).all(|w| w[1] >= w[0] - 1e-6));
            assert!(curve[0] < 0.01 && curve[BINS - 1] > 0.99);
        }
    }

    #[test]
    fn noise_is_measured_on_flat_areas() {
        // Flat grey with +-2 levels of noise: a standard deviation of about
        // 1.4 levels.
        let picture = hazy_card(320, 240);
        let sigma = noise(&picture) * 255.0;
        assert!((0.5..3.0).contains(&sigma), "{sigma}");
        let flat = Picture { width: 64, height: 64, pixels: vec![egui::Color32::GRAY; 64 * 64] };
        assert_eq!(noise(&flat), 0.0);
    }

    #[test]
    fn presets_cycle_back_to_off() {
        let mut s = Settings::default();
        let mut seen = vec![];
        for _ in 0..Settings::PRESETS.len() {
            s.strength = s.next();
            seen.push(s.strength);
        }
        assert_eq!(seen, [25.0, 50.0, 75.0, 100.0, 0.0]);
        assert!(!Settings { strength: 0.0 }.on());
        assert_eq!(Settings { strength: 250.0 }.amount(), 1.0);
    }

    #[test]
    fn small_pictures_give_no_statistics() {
        let tiny = Picture { width: 6, height: 6, pixels: vec![egui::Color32::GRAY; 36] };
        assert!(Estimator::default().update(&tiny, 1.0).is_none());
    }
}
