//! Tells a live picture from "no signal": a blank screen, a frozen frame or
//! analog snow. Used to start and stop recordings per flight.
//!
//! The picture is reduced to a grid of cell brightness means. Three cheap
//! measures decide each frame:
//!
//! - `spread`: how much the cells differ. A blank screen (black, blue, grey)
//!   has almost none.
//! - `motion`: how much the cells changed since the last frame. A no-signal
//!   slide or frozen frame from a digital link does not change at all.
//! - `noise` and `match`: snow differs strongly from pixel to pixel and has
//!   nothing in common with the frame before; a weak but real picture still
//!   matches the previous frame.
//!
//! Doubt is resolved towards "picture": recording a few seconds too much is
//! better than cutting a flight.

use std::time::{Duration, Instant};

use egui::Color32;

const COLS: usize = 32;
const ROWS: usize = 18;

/// Cells differ by less than this (of 255): a blank screen.
const FLAT_SPREAD: f32 = 4.0;
/// Cells changed by less than this on average: a frozen picture.
const FROZEN_MOTION: f32 = 0.05;
/// Mean difference of neighbouring pixels above this is noise, not detail.
const SNOW_NOISE: f32 = 28.0;
/// Below this correlation with the previous frame there is no stable picture.
const SNOW_MATCH: f32 = 0.6;

/// A picture must hold this long before the signal counts as back.
const RISE: Duration = Duration::from_millis(500);
/// Bad frames shorter than this do not restart the wait above.
const RISE_GAP: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub spread: f32,
    pub motion: f32,
    pub noise: f32,
    pub matching: f32,
    /// Verdict for this single frame.
    pub picture: bool,
}

#[derive(Default)]
pub struct Detector {
    prev: Vec<f32>,
    live: bool,
    run_start: Option<Instant>,
    last_picture: Option<Instant>,
}

impl Detector {
    pub fn reset(&mut self) {
        *self = Detector::default();
    }

    /// Takes the next shown frame. Returns whether the signal is live now and
    /// the measures of this frame. `grace` is how long the picture may be
    /// missing before the signal counts as lost.
    pub fn push(
        &mut self,
        pixels: &[Color32],
        width: usize,
        height: usize,
        now: Instant,
        grace: Duration,
    ) -> (bool, Metrics) {
        let metrics = self.measure(pixels, width, height);

        if metrics.picture {
            self.last_picture = Some(now);
            if !self.live {
                let start = *self.run_start.get_or_insert(now);
                if now.duration_since(start) >= RISE {
                    self.live = true;
                    self.run_start = None;
                }
            }
        } else {
            let since = self.last_picture.map(|t| now.duration_since(t));
            if self.live {
                if since.is_none_or(|d| d > grace) {
                    self.live = false;
                    self.run_start = None;
                }
            } else if since.is_none_or(|d| d > RISE_GAP) {
                self.run_start = None;
            }
        }
        (self.live, metrics)
    }

    fn measure(&mut self, pixels: &[Color32], width: usize, height: usize) -> Metrics {
        if width < COLS * 2 || height < ROWS * 2 || pixels.len() < width * height {
            // Too small to judge: never block a recording because of it.
            self.prev.clear();
            return Metrics { picture: true, ..Metrics::default() };
        }

        let luma = |p: Color32| (2 * p.r() as u32 + 5 * p.g() as u32 + p.b() as u32) / 8;
        let (cell_w, cell_h) = (width / COLS, height / ROWS);
        let (step_x, step_y) = ((cell_w / 4).max(1), (cell_h / 4).max(1));

        let mut means = Vec::with_capacity(COLS * ROWS);
        let mut noise_sum = 0u64;
        let mut noise_count = 0u64;
        for row in 0..ROWS {
            for col in 0..COLS {
                let (x0, y0) = (col * cell_w, row * cell_h);
                let mut sum = 0u32;
                let mut count = 0u32;
                let mut y = y0;
                while y < y0 + cell_h {
                    let line = &pixels[y * width..(y + 1) * width];
                    let mut x = x0;
                    while x < x0 + cell_w {
                        let a = luma(line[x]);
                        sum += a;
                        count += 1;
                        if x + 1 < width {
                            noise_sum += a.abs_diff(luma(line[x + 1])) as u64;
                            noise_count += 1;
                        }
                        x += step_x;
                    }
                    y += step_y;
                }
                means.push(sum as f32 / count.max(1) as f32);
            }
        }

        let n = means.len() as f32;
        let mean = means.iter().sum::<f32>() / n;
        let variance = means.iter().map(|m| (m - mean) * (m - mean)).sum::<f32>() / n;
        let spread = variance.sqrt();
        let noise = noise_sum as f32 / noise_count.max(1) as f32;

        let have_prev = self.prev.len() == means.len();
        let (motion, matching) = if have_prev {
            let motion = means.iter().zip(&self.prev).map(|(a, b)| (a - b).abs()).sum::<f32>() / n;
            let prev_mean = self.prev.iter().sum::<f32>() / n;
            let prev_var = self.prev.iter().map(|m| (m - prev_mean) * (m - prev_mean)).sum::<f32>() / n;
            let covariance =
                means.iter().zip(&self.prev).map(|(a, b)| (a - mean) * (b - prev_mean)).sum::<f32>() / n;
            let denominator = (variance * prev_var).sqrt();
            let matching = if denominator > 1e-3 { covariance / denominator } else { 0.0 };
            (motion, matching)
        } else {
            (0.0, 1.0)
        };
        self.prev = means;

        let flat = spread < FLAT_SPREAD;
        let frozen = have_prev && motion < FROZEN_MOTION;
        let snow = noise > SNOW_NOISE && matching < SNOW_MATCH;
        Metrics { spread, motion, noise, matching, picture: !(flat || frozen || snow) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 320;
    const H: usize = 240;
    const GRACE: Duration = Duration::from_secs(3);
    const FRAME: Duration = Duration::from_millis(33);

    fn scene(shift: usize) -> Vec<Color32> {
        (0..W * H)
            .map(|i| {
                let (x, y) = (i % W, i / W);
                let v = ((((x + shift) / 20) * 37 + (y / 20) * 53) % 200 + 20) as u8;
                Color32::from_rgb(v, v, v)
            })
            .collect()
    }

    fn solid(v: u8) -> Vec<Color32> {
        vec![Color32::from_rgb(v, v, v); W * H]
    }

    fn snow(seed: &mut u64) -> Vec<Color32> {
        (0..W * H)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                let v = (*seed >> 24) as u8;
                Color32::from_rgb(v, v, v)
            })
            .collect()
    }

    /// Feeds `frames` produced by `make` and returns the state after the last one.
    fn feed(
        det: &mut Detector,
        now: &mut Instant,
        frames: usize,
        mut make: impl FnMut(usize) -> Vec<Color32>,
    ) -> bool {
        let mut live = false;
        for i in 0..frames {
            *now += FRAME;
            live = det.push(&make(i), W, H, *now, GRACE).0;
        }
        live
    }

    #[test]
    fn moving_scene_becomes_live_after_half_a_second() {
        let mut det = Detector::default();
        let mut now = Instant::now();
        assert!(!feed(&mut det, &mut now, 8, |i| scene(i * 3)), "too early");
        assert!(feed(&mut det, &mut now, 20, |i| scene(100 + i * 3)));
    }

    #[test]
    fn black_frozen_and_snow_all_end_the_signal_after_the_grace_time() {
        let mut seed = 0x1234_5678_9ABC_DEF1u64;
        type Maker = Box<dyn FnMut(usize) -> Vec<Color32>>;
        let cases: [(&str, Maker); 3] = [
            ("black", Box::new(|_| solid(16))),
            ("frozen", Box::new(|_| scene(7))),
            ("snow", Box::new(move |_| snow(&mut seed))),
        ];
        for (name, mut make) in cases {
            let mut det = Detector::default();
            let mut now = Instant::now();
            assert!(feed(&mut det, &mut now, 30, |i| scene(i * 3)), "{name}: not live");
            // Two seconds without a picture: still inside the grace time.
            assert!(feed(&mut det, &mut now, 60, &mut make), "{name}: lost too early");
            // Two more: now it is gone.
            assert!(!feed(&mut det, &mut now, 60, &mut make), "{name}: still live");
        }
    }

    #[test]
    fn short_dropout_keeps_the_signal() {
        let mut det = Detector::default();
        let mut now = Instant::now();
        assert!(feed(&mut det, &mut now, 30, |i| scene(i * 3)));
        let mut seed = 99u64;
        assert!(feed(&mut det, &mut now, 45, |_| snow(&mut seed)));
        assert!(feed(&mut det, &mut now, 5, |i| scene(200 + i * 3)));
        // The grace time starts again after the picture came back.
        assert!(feed(&mut det, &mut now, 60, |_| solid(0)));
    }

    #[test]
    fn repeated_frames_do_not_stop_a_live_signal_or_its_start() {
        // A 25 fps picture in a 30 fps stream repeats every sixth frame.
        let mut det = Detector::default();
        let mut now = Instant::now();
        let with_repeats = |i: usize| scene((i - i / 6) * 3);
        assert!(feed(&mut det, &mut now, 30, with_repeats));
        assert!(feed(&mut det, &mut now, 300, with_repeats));
    }

    #[test]
    fn noisy_but_real_picture_counts_as_picture() {
        let mut det = Detector::default();
        let mut now = Instant::now();
        let mut seed = 7u64;
        let live = feed(&mut det, &mut now, 40, |i| {
            let noise = snow(&mut seed);
            scene(i * 3)
                .into_iter()
                .zip(noise)
                .map(|(s, n)| {
                    // Half picture, half noise: a link at the edge of its range.
                    let v = (s.r() as u16 / 2 + n.r() as u16 / 2) as u8;
                    Color32::from_rgb(v, v, v)
                })
                .collect()
        });
        assert!(live);
    }
}
