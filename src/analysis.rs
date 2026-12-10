//! Statistics for the picture tools, made on a thread of their own: the
//! decode thread hands over its newest picture without waiting (an older
//! one not yet taken is replaced), so the live picture never waits for them.
//! The window and the stream use the newest statistics with whatever
//! picture they show.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::decode::Picture;
use crate::engine::Shared;
use crate::{focus, haze};

/// The newest statistics.
#[derive(Debug, Default)]
pub struct Stats {
    /// Counts up with every new set, so GPU users know to upload again.
    pub generation: u64,
    pub haze: Option<haze::Stats>,
    pub focus: Option<focus::Stats>,
}

/// Where the decode thread leaves pictures for the analysis.
#[derive(Default)]
pub struct Slot {
    picture: Mutex<Option<Arc<Picture>>>,
    ready: Condvar,
}

impl Slot {
    pub fn give(&self, picture: Arc<Picture>) {
        *self.picture.lock().unwrap() = Some(picture);
        self.ready.notify_one();
    }

    pub fn wake(&self) {
        self.ready.notify_all();
    }

    /// Waits for the next picture; `None` once `shutdown` is set.
    pub fn take(&self, shutdown: &AtomicBool) -> Option<Arc<Picture>> {
        let mut held = self.picture.lock().unwrap();
        loop {
            if shutdown.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(picture) = held.take() {
                return Some(picture);
            }
            held = self.ready.wait_timeout(held, Duration::from_millis(200)).unwrap().0;
        }
    }
}

/// Whether the settings ask for any statistics.
pub fn wanted(config: &crate::config::Config) -> bool {
    config.haze.on() || config.focus.on
}

pub fn run(shared: Arc<Shared>) {
    let mut haze = haze::Estimator::default();
    let mut focus_before: Option<focus::Stats> = None;
    let mut focus_logged = Instant::now();
    let mut generation = 0;
    loop {
        let Some(picture) = shared.analysis.take(&shared.shutdown) else { return };
        let (haze_amount, focus_on) = {
            let config = shared.config.lock().unwrap();
            (config.haze.amount(), config.focus.on)
        };
        let mut stats = Stats::default();
        if haze_amount > 0.0 {
            stats.haze = haze.update(&picture, haze_amount);
        } else {
            haze.reset();
        }
        if focus_on {
            let noise = stats.haze.as_ref().map_or_else(|| haze::noise(&picture), |h| h.noise);
            let area = focus::region(*shared.zoom.lock().unwrap());
            stats.focus = focus::measure(&picture, area, noise);
            // A little steadier than one frame, which the noise shakes.
            if let (Some(now), Some(before)) = (stats.focus.as_mut(), focus_before.filter(|b| b.source == (picture.width, picture.height))) {
                now.sharpness = 0.5 * (now.sharpness + before.sharpness);
            }
            focus_before = stats.focus;
            if let Some(f) = stats.focus.filter(|_| focus_logged.elapsed() >= Duration::from_secs(1)) {
                log::debug!("focus: sharpness {:.0}, peaking from {:.3}", f.sharpness, f.threshold);
                focus_logged = Instant::now();
            }
        }
        generation += 1;
        stats.generation = generation;
        *shared.stats.lock().unwrap() = Some(Arc::new(stats));
    }
}
