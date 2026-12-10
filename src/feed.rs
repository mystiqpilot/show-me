//! Pictures for an ffmpeg output, prepared away from the live path.
//!
//! The decode thread hands each new picture (or, for a stream, one per
//! stream frame) to a feed without waiting. The feed's own thread paints
//! the OSD into it, converts it to NV12 and passes it to the ffmpeg sink,
//! which drops frames rather than block when ffmpeg falls behind.
//!
//! A stream's feed keeps the stream up when pictures stop coming (the
//! device was pulled or stalls): it sends the last picture again at the
//! stream's rate, with a small mark that it is frozen, until new ones come.
//!
//! The stream always goes this way, so it shows what the window shows:
//! brightness, contrast, thermal palette, anti-haze and the custom shader
//! (run on a GPU device of the feed's own), the wheel zoom if asked and the OSD. A recording goes this way only
//! when the OSD is to be burnt into it, and then takes the picture from
//! before the adjustments, without the shader.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::capture::{PixFmt, RawFrame};
use crate::config::Overlay;
use crate::decode::Picture;
use crate::analysis::Stats;
use crate::chain::{self, Headless, Tools};
use crate::ffmpeg::Feeder;
use crate::osd;
use crate::shader::{Compiled, Mouse};
use crate::images;
use crate::zoom;

/// Without a new picture for this long the picture counts as frozen: the
/// window marks it, a stream sends it again with a mark.
pub const FREEZE_AFTER: Duration = Duration::from_millis(500);

/// What a feed paints over each picture, read anew for every frame.
pub struct Inputs {
    pub overlay: Overlay,
    /// The built-in tools and their newest statistics.
    pub tools: Tools,
    pub stats: Option<Arc<Stats>>,
    pub shader: Option<Arc<Compiled>>,
    pub mouse: Mouse,
    /// The window's zoom, when this output carries it.
    pub zoom: zoom::Shown,
    /// The user's images this output shows.
    pub images: Vec<images::Item>,
    /// Object detection's newest boxes, when this output shows them.
    pub boxes: Option<Arc<crate::detect::Found>>,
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
        // A stream holds its last picture; a recording ends with the device.
        let hold = (!raw && fps > 0.0).then(|| Duration::from_secs_f64(1.0 / fps));
        let spawned = std::thread::Builder::new()
            .name("osd-feed".into())
            .spawn(move || run(thread_slot, feeder, width, height, hold, inputs));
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

/// `hold` is the frame time at which the last picture is sent again once it
/// is frozen; `None` sends only new pictures.
fn run(
    slot: Arc<Slot>,
    feeder: Feeder,
    width: u32,
    height: u32,
    hold: Option<Duration>,
    inputs: impl Fn() -> Inputs,
) {
    let mut painter = osd::Painter::default();
    let mut image_painter = images::Painter::default();
    // Made when an effect is first wanted; `Err` once it proved impossible.
    let mut gpu: Option<Result<Headless, ()>> = None;
    // The last new picture with its capture time, and when it was last sent again.
    let mut last: Option<(Arc<Picture>, Instant)> = None;
    let mut repeated: Option<Instant> = None;
    loop {
        let taken = {
            let mut held = slot.picture.lock().unwrap();
            loop {
                if slot.closed.load(Ordering::Relaxed) {
                    // Dropping the feeder lets the sink end its input.
                    return;
                }
                if let Some(taken) = held.take() {
                    break Some(taken);
                }
                let mut wait = Duration::from_millis(200);
                if let (Some(frame_time), Some((_, captured))) = (hold, &last) {
                    let now = Instant::now();
                    let due = (*captured + FREEZE_AFTER).max(repeated.map_or(now, |t| t + frame_time));
                    if now >= due {
                        break None;
                    }
                    wait = wait.min(due - now);
                }
                held = slot.ready.wait_timeout(held, wait).unwrap().0;
            }
        };
        let (picture, ts, frozen) = match taken {
            Some((picture, ts)) => {
                if hold.is_some() {
                    last = Some((picture.clone(), ts));
                    repeated = None;
                }
                (picture, ts, None)
            }
            None => {
                let Some((picture, captured)) = last.clone() else { continue };
                let now = Instant::now();
                repeated = Some(now);
                (picture, now, Some(now.saturating_duration_since(captured)))
            }
        };
        if (picture.width & !1) as u32 != width || (picture.height & !1) as u32 != height {
            continue;
        }
        let now = chrono::Local::now().naive_local();
        let inputs = inputs();
        let mut picture = picture;
        if chain::Chain::wanted(&inputs.tools, inputs.shader.as_ref()) {
            let device = gpu.get_or_insert_with(|| {
                Headless::new().map_err(|e| log::warn!("{e}: the stream goes without the effects"))
            });
            let frame = chain::Frame {
                picture: &picture,
                ts,
                tools: inputs.tools,
                stats: inputs.stats.as_deref(),
                shader: inputs.shader.as_ref(),
                mouse: inputs.mouse,
            };
            if let Ok(device) = device
                && let Some(done) = device.process(&frame)
            {
                picture = Arc::new(done);
            }
        }
        // Boxes on the whole picture, so that zoom crops them with it.
        if let Some(found) = crate::detect::fresh(inputs.boxes.clone(), (picture.width, picture.height))
            && let Some(boxed) = crate::detect::paint::paint(&picture, &found)
        {
            picture = Arc::new(boxed);
        }
        // Zoomed after the effect and before the OSD, as in the window.
        if let Some(zoomed) = zoom::apply(&picture, &inputs.zoom) {
            picture = Arc::new(zoomed);
        }
        // The user's images over it, under the OSD.
        if let Some(with_images) = image_painter.paint(&picture, &inputs.images) {
            picture = Arc::new(with_images);
        }
        let (w, h, data) = painter.nv12(&picture, &inputs.overlay, now, frozen);
        drop(picture);
        feeder.push(&Arc::new(RawFrame { fmt: PixFmt::Nv12, width: w, height: h, data, ts, generation: 0 }));
    }
}
