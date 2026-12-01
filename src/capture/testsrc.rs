//! Built-in video source for trying the app and for automated tests without
//! hardware. Enabled by the environment:
//!
//! - `SHOWME_TEST_SOURCE=pattern` — generated YUYV picture, or a path to a raw
//!   `.mjpeg` file (concatenated JPEG frames, as `ffmpeg -f mjpeg` writes).
//! - `SHOWME_TEST_SIZE=640x480`, `SHOWME_TEST_FPS=30` — for the generated picture.
//! - `SHOWME_TEST_SCRIPT=live:6,snow:5,black:4,freeze:4,gone:5` — what the source
//!   shows over time, in seconds per phase, repeated for ever. `gone` unplugs
//!   the device. An MJPEG file shows a frozen frame in `snow` and `black`.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};

use super::{DeviceInfo, Mode, PixFmt, ReadError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Live,
    Snow,
    Black,
    Freeze,
    Gone,
}

struct Setup {
    source: String,
    width: u32,
    height: u32,
    fps: u32,
    script: Vec<(Phase, f64)>,
    start: Instant,
}

fn setup() -> Option<&'static Setup> {
    static SETUP: OnceLock<Option<Setup>> = OnceLock::new();
    SETUP
        .get_or_init(|| {
            let source = std::env::var("SHOWME_TEST_SOURCE").ok().filter(|s| !s.is_empty())?;
            let (width, height) = std::env::var("SHOWME_TEST_SIZE")
                .ok()
                .and_then(|s| {
                    let (w, h) = s.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?))
                })
                .unwrap_or((640, 480));
            let fps = std::env::var("SHOWME_TEST_FPS")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|f| *f > 0)
                .unwrap_or(30);
            let script = std::env::var("SHOWME_TEST_SCRIPT")
                .ok()
                .map(|s| parse_script(&s))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| vec![(Phase::Live, 1e9)]);
            Some(Setup { source, width, height, fps, script, start: Instant::now() })
        })
        .as_ref()
}

fn parse_script(text: &str) -> Vec<(Phase, f64)> {
    text.split(',')
        .filter_map(|item| {
            let (name, secs) = item.trim().split_once(':')?;
            let phase = match name {
                "live" => Phase::Live,
                "snow" => Phase::Snow,
                "black" => Phase::Black,
                "freeze" => Phase::Freeze,
                "gone" => Phase::Gone,
                _ => return None,
            };
            let secs: f64 = secs.parse().ok()?;
            (secs > 0.0).then_some((phase, secs))
        })
        .collect()
}

fn phase_now(setup: &Setup) -> Phase {
    let total: f64 = setup.script.iter().map(|(_, s)| s).sum();
    let mut t = setup.start.elapsed().as_secs_f64() % total;
    for (phase, secs) in &setup.script {
        if t < *secs {
            return *phase;
        }
        t -= secs;
    }
    Phase::Live
}

pub fn enabled() -> bool {
    setup().is_some()
}

pub fn list_devices() -> Vec<DeviceInfo> {
    match setup() {
        Some(s) if phase_now(s) != Phase::Gone => {
            vec![DeviceInfo { id: "test".into(), name: "Test source".into() }]
        }
        _ => Vec::new(),
    }
}

enum Kind {
    Pattern,
    /// Byte ranges of the JPEG frames inside `data`.
    Mjpeg {
        data: Vec<u8>,
        frames: Vec<(usize, usize)>,
    },
}

pub struct Stream {
    setup: &'static Setup,
    kind: Kind,
    mode: Mode,
    next: Instant,
    n: u64,
    rng: u64,
    last_live: Vec<u8>,
}

impl Stream {
    pub fn open() -> anyhow::Result<(Self, Vec<Mode>, Mode)> {
        let setup = setup().context("test source is not enabled")?;
        if phase_now(setup) == Phase::Gone {
            bail!("test source is unplugged");
        }
        let (kind, fmt, width, height) = if setup.source == "pattern" {
            (Kind::Pattern, PixFmt::Yuyv, setup.width, setup.height)
        } else {
            let data =
                std::fs::read(&setup.source).with_context(|| format!("cannot read {}", setup.source))?;
            let frames = split_jpegs(&data);
            let first = frames.first().ok_or_else(|| anyhow!("no JPEG frames in the file"))?;
            let (w, h) = crate::decode::jpeg_size(&data[first.0..first.1])
                .context("cannot read the first JPEG frame")?;
            (Kind::Mjpeg { data, frames }, PixFmt::Mjpeg, w, h)
        };
        let mode = Mode { fmt, width, height, fps_num: setup.fps, fps_den: 1 };
        let stream = Stream {
            setup,
            kind,
            mode,
            next: Instant::now(),
            n: 0,
            rng: 0x9E37_79B9_7F4A_7C15,
            last_live: Vec::new(),
        };
        Ok((stream, vec![mode], mode))
    }

    pub fn read(&mut self) -> Result<Vec<u8>, ReadError> {
        let now = Instant::now();
        if self.next > now {
            std::thread::sleep(self.next - now);
        } else if now - self.next > Duration::from_secs(1) {
            self.next = now;
        }
        self.next += Duration::from_secs_f64(1.0 / self.setup.fps as f64);

        let phase = phase_now(self.setup);
        if phase == Phase::Gone {
            return Err(ReadError::Lost("test source unplugged".into()));
        }
        self.n += 1;
        let frozen = !self.last_live.is_empty()
            && (phase == Phase::Freeze || (matches!(self.kind, Kind::Mjpeg { .. }) && phase != Phase::Live));
        if frozen {
            return Ok(self.last_live.clone());
        }
        let frame = match &self.kind {
            Kind::Mjpeg { data, frames } => {
                let (a, b) = frames[(self.n as usize) % frames.len()];
                data[a..b].to_vec()
            }
            Kind::Pattern => match phase {
                Phase::Snow => self.snow(),
                Phase::Black => self.black(),
                _ => self.pattern(),
            },
        };
        if phase == Phase::Live || self.last_live.is_empty() {
            self.last_live = frame.clone();
        }
        Ok(frame)
    }

    /// Moving stripes with a bouncing bright box: clear structure and motion.
    fn pattern(&self) -> Vec<u8> {
        let (w, h) = (self.mode.width as usize, self.mode.height as usize);
        let n = self.n as usize;
        let mut out = vec![0u8; w * h * 2];
        let box_size = h / 6;
        let span_x = (w - box_size).max(1);
        let span_y = (h - box_size).max(1);
        let bounce = |pos: usize, span: usize| {
            let p = pos % (2 * span);
            if p < span { p } else { 2 * span - p }
        };
        let (bx, by) = (bounce(n * 5, span_x), bounce(n * 3, span_y));
        for y in 0..h {
            let row = &mut out[y * w * 2..(y + 1) * w * 2];
            let v = (96 + y * 64 / h) as u8;
            for x in 0..w {
                let in_box = x >= bx && x < bx + box_size && y >= by && y < by + box_size;
                let stripes = ((((x + n * 4) / 16 + y / 16) % 8) * 24 + 32) as u8;
                row[x * 2] = if in_box { 235 } else { stripes };
                row[x * 2 + 1] = if x % 2 == 0 { (96 + x * 64 / w) as u8 } else { v };
            }
        }
        out
    }

    fn snow(&mut self) -> Vec<u8> {
        let len = self.mode.width as usize * self.mode.height as usize * 2;
        let mut out = vec![128u8; len];
        for px in out.as_chunks_mut::<2>().0 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            px[0] = (self.rng >> 24) as u8;
        }
        out
    }

    fn black(&self) -> Vec<u8> {
        let len = self.mode.width as usize * self.mode.height as usize * 2;
        let mut out = vec![128u8; len];
        for px in out.as_chunks_mut::<2>().0 {
            px[0] = 16;
        }
        out
    }
}

/// Finds the JPEG frames (start-of-image to end-of-image) in a raw MJPEG stream.
fn split_jpegs(data: &[u8]) -> Vec<(usize, usize)> {
    let mut frames = Vec::new();
    let mut start = None;
    let mut i = 0;
    while i + 1 < data.len() {
        if data[i] == 0xFF {
            match data[i + 1] {
                0xD8 if start.is_none() => start = Some(i),
                0xD9 => {
                    if let Some(s) = start.take() {
                        frames.push((s, i + 2));
                    }
                }
                _ => {}
            }
            // A run of 0xFF is padding: the marker byte follows the last one.
            i += if data[i + 1] == 0xFF { 1 } else { 2 };
        } else {
            i += 1;
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_parsed_and_bad_items_are_skipped() {
        let script = parse_script("live:6, snow:2.5,oops,gone:1,black:0");
        assert_eq!(script, vec![(Phase::Live, 6.0), (Phase::Snow, 2.5), (Phase::Gone, 1.0)]);
    }

    #[test]
    fn jpeg_frames_are_split_at_their_markers() {
        let data = [0xFF, 0xD8, 1, 2, 0xFF, 0x00, 3, 0xFF, 0xD9, 0xFF, 0xD8, 9, 0xFF, 0xD9];
        assert_eq!(split_jpegs(&data), vec![(0, 9), (9, 14)]);
    }
}
