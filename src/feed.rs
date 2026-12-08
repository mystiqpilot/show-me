//! Pictures for an ffmpeg output, prepared away from the live path.
//!
//! The decode thread hands each new picture (or, for a stream, one per
//! stream frame) to a feed without waiting. The feed's own thread paints
//! the OSD into it, converts it to NV12 and passes it to the ffmpeg sink,
//! which drops frames rather than block when ffmpeg falls behind.
//!
//! The stream always goes this way, so it shows what the window shows:
//! brightness, contrast, thermal palette, the custom shader (run on a GPU
//! device of the feed's own) and the OSD. A recording goes this way only
//! when the OSD is to be burnt into it, and then takes the picture from
//! before the adjustments, without the shader.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::capture::{PixFmt, RawFrame};
use crate::config::Overlay;
use crate::decode::Picture;
use crate::effect::Headless;
use crate::ffmpeg::Feeder;
use crate::osd;
use crate::shader::{Compiled, Mouse};

/// What a feed paints over each picture, read anew for every frame.
pub struct Inputs {
    pub overlay: Overlay,
    pub shader: Option<Arc<Compiled>>,
    pub mouse: Mouse,
}

struct Slot {
    picture: Mutex<Option<(Arc<Picture>, Instant)>>,
    ready: Condvar,
    closed: AtomicBool,
}

pub struct Feed {
    slot: Arc<Slot>,
    /// Least time between two pictures taken; zero takes every one.
    every: Duration,
    last: Option<Instant>,
}

impl Feed {
    /// `width` and `height` are the even frame size the sink was started
    /// with; pictures of another size (a mode change) are skipped. `inputs`
    /// gives the OSD and the effect, read anew for every frame. A `raw` feed
    /// (a recording) takes every picture, a stream's only as many as its rate.
    pub fn start(
        feeder: Feeder,
        width: u32,
        height: u32,
        fps: f64,
        raw: bool,
        inputs: impl Fn() -> Inputs + Send + 'static,
    ) -> Feed {
        let slot = Arc::new(Slot { picture: Mutex::new(None), ready: Condvar::new(), closed: AtomicBool::new(false) });
        let thread_slot = slot.clone();
        let spawned = std::thread::Builder::new()
            .name("osd-feed".into())
            .spawn(move || run(thread_slot, feeder, width, height, inputs));
        if let Err(e) = spawned {
            log::warn!("cannot start the frame feed: {e}");
        }
        // A little under the frame time, so that capture jitter does not
        // make every other frame miss.
        let every = if raw || fps <= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(0.9 / fps) };
        Feed { slot, every, last: None }
    }

    /// Whether the picture captured at `ts` is wanted.
    pub fn wants(&self, ts: Instant) -> bool {
        self.last.is_none_or(|last| ts.saturating_duration_since(last) >= self.every)
    }

    /// Hands over a picture; an older one not yet taken is replaced.
    pub fn give(&mut self, picture: Arc<Picture>, ts: Instant) {
        self.last = Some(ts);
        *self.slot.picture.lock().unwrap() = Some((picture, ts));
        self.slot.ready.notify_one();
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.slot.closed.store(true, Ordering::Relaxed);
        self.slot.ready.notify_all();
    }
}

fn run(slot: Arc<Slot>, feeder: Feeder, width: u32, height: u32, inputs: impl Fn() -> Inputs) {
    let mut painter = osd::Painter::default();
    // Made when an effect is first wanted; `Err` once it proved impossible.
    let mut gpu: Option<Result<Headless, ()>> = None;
    loop {
        let (picture, ts) = {
            let mut held = slot.picture.lock().unwrap();
            loop {
                if slot.closed.load(Ordering::Relaxed) {
                    // Dropping the feeder lets the sink end its input.
                    return;
                }
                if let Some(taken) = held.take() {
                    break taken;
                }
                held = slot.ready.wait_timeout(held, Duration::from_millis(200)).unwrap().0;
            }
        };
        if (picture.width & !1) as u32 != width || (picture.height & !1) as u32 != height {
            continue;
        }
        let now = chrono::Local::now().naive_local();
        let inputs = inputs();
        let mut picture = picture;
        if let Some(shader) = &inputs.shader {
            let device = gpu.get_or_insert_with(|| {
                Headless::new().map_err(|e| log::warn!("{e}: the stream goes without the effect"))
            });
            if let Ok(device) = device
                && let Some(done) = device.process(shader, &picture, ts, inputs.mouse)
            {
                picture = Arc::new(done);
            }
        }
        let (w, h, data) = painter.nv12(&picture, &inputs.overlay, now);
        drop(picture);
        feeder.push(&Arc::new(RawFrame { fmt: PixFmt::Nv12, width: w, height: h, data, ts, generation: 0 }));
    }
}
