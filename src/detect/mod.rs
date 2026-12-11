//! Object detection: a model from the Hugging Face Hub (or a file) finds
//! objects in the picture, and the window and the stream draw boxes around
//! them. It runs on a thread of its own on the newest picture the decode
//! thread left, so a slow model shows its boxes a little late and less
//! often, but never slows the picture.
//!
//! ONNX Runtime is loaded when detection is first turned on, never before,
//! from the program's own files (`tools/onnxruntime.sh` puts it there for
//! builds, the release archives carry it) or from the system. Without
//! detection the program loads nothing of it.

mod hub;
mod model;
pub mod paint;
#[cfg(windows)]
mod vcruntime;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::analysis::Slot;

/// Filled in as the model to start from: the ONNX copy of RT-DETRv2 (R18),
/// a small, fast and widely used detector of the 80 everyday COCO classes.
pub const DEFAULT_MODEL: &str = "onnx-community/rtdetr_v2_r18vd-ONNX";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    /// A Hugging Face model id (`owner/name`), a `.onnx` file or a folder.
    pub model: String,
    /// The `.onnx` file in the model's folder or repository, when not the usual one.
    pub file: String,
    /// What to show, by class name, separated by commas; empty: everything.
    pub classes: String,
    /// The least score (0 to 100) of what is shown.
    pub score: f32,
    pub in_window: bool,
    pub in_stream: bool,
    /// A short chime when something appears (the menu switch).
    pub sound: bool,
    /// The classes that sound, by name, separated by commas; empty: every shown box.
    pub sound_classes: String,
    /// The chime's volume, 0 to 1.
    pub sound_volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: false,
            model: DEFAULT_MODEL.into(),
            file: String::new(),
            classes: String::new(),
            score: 50.0,
            in_window: true,
            in_stream: true,
            sound: false,
            sound_classes: String::new(),
            sound_volume: 0.6,
        }
    }
}

impl Settings {
    /// The class names asked for, lower case.
    fn wanted(&self) -> Vec<String> {
        self.classes.split(',').map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty()).collect()
    }
}

/// One box to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// Corners as shares (0 to 1) of the picture's width and height.
    pub rect: [f32; 4],
    pub label: String,
    pub score: f32,
    pub colour: [u8; 3],
}

/// What the newest picture showed.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// The picture size it was found in.
    pub source: (usize, usize),
    pub boxes: Vec<Shown>,
    pub at: Option<Instant>,
    /// How long the model takes for a picture.
    pub took: Duration,
}

/// What detection is doing, for the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Off,
    Loading,
    Downloading { file: String, done: u64, total: u64 },
    Ready { classes: usize, ms: f32 },
    Failed(String),
}

#[derive(Default)]
pub struct Shared {
    /// Pictures from the decode thread.
    pub slot: Slot,
    pub found: Mutex<Option<Arc<Found>>>,
    pub state: Mutex<State>,
}

/// Light colours that black text reads on, told apart at a glance.
const PALETTE: [[u8; 3]; 12] = [
    [255, 214, 10],
    [72, 219, 251],
    [255, 121, 121],
    [123, 237, 159],
    [255, 159, 67],
    [190, 150, 255],
    [255, 140, 220],
    [160, 230, 60],
    [80, 210, 200],
    [255, 190, 150],
    [150, 190, 255],
    [230, 230, 230],
];

/// A colour per class; classes next to each other in a model's list (often
/// related, as cat and dog) get colours well apart.
pub fn colour(class: usize) -> [u8; 3] {
    PALETTE[(class * 5) % PALETTE.len()]
}

/// Where ONNX Runtime may be, in the order tried.
fn runtime_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = ["SHOWME_ONNXRUNTIME", "ORT_DYLIB_PATH"]
        .iter()
        .filter_map(|v| std::env::var_os(v).filter(|p| !p.is_empty()).map(PathBuf::from))
        .collect();
    #[cfg(target_os = "android")]
    {
        // Beside the bundled ffmpeg, in the app's library folder.
        if let Some(dir) = std::env::var_os("SHOWME_FFMPEG").map(PathBuf::from).and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            paths.push(dir.join("libonnxruntime.so"));
        }
        paths.push("libonnxruntime.so".into());
    }
    // The release archives carry it: in an `onnxruntime` folder with the
    // C++ runtime it needs (Windows zips, see vcruntime.rs), beside the
    // program (the Linux tar.gz) or in `lib/show-me` next to `bin` (the
    // AppImage, an install under /usr/local).
    #[cfg(not(target_os = "android"))]
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        #[cfg(windows)]
        paths.extend([dir.join("onnxruntime").join("onnxruntime.dll"), dir.join("onnxruntime.dll")]);
        #[cfg(unix)]
        {
            paths.push(dir.join("libonnxruntime.so.1"));
            paths.push(dir.join("../lib/show-me/libonnxruntime.so.1"));
        }
    }
    // Then wherever the system keeps libraries.
    #[cfg(windows)]
    paths.push("onnxruntime.dll".into());
    #[cfg(all(unix, not(target_os = "android")))]
    paths.extend(["libonnxruntime.so.1", "libonnxruntime.so"].map(PathBuf::from));
    paths
}

fn runtime() -> Result<ort::environment::Environment, String> {
    let mut why = String::from("no library");
    // A copy that is there but does not load (on Windows: the Visual C++
    // runtime it needs is missing).
    let mut unloadable: Option<(PathBuf, String)> = None;
    for path in runtime_paths() {
        if path.is_absolute() && !path.exists() {
            continue;
        }
        #[cfg(windows)]
        if let Some(dir) = path.parent().filter(|_| path.is_absolute()) {
            vcruntime::prepare(dir);
        }
        match ort::init_from(&path) {
            Ok(builder) => {
                log::info!("detection: ONNX Runtime from {}", path.display());
                return builder.with_name("show-me").build().map_err(|e| e.to_string());
            }
            Err(e) => {
                log::debug!("ONNX Runtime from {}: {e}", path.display());
                why = e.to_string();
                if path.is_absolute() && unloadable.is_none() {
                    unloadable = Some((path, why.clone()));
                }
            }
        }
    }
    if let Some((path, why)) = unloadable {
        return Err(if cfg!(windows) {
            format!(
                "{} does not load; it needs the Microsoft Visual C++ Redistributable (x64), \
                 which the portable zip carries: {why}",
                path.display()
            )
        } else {
            format!("{} does not load: {why}", path.display())
        });
    }
    let name = if cfg!(windows) { "onnxruntime.dll" } else { "libonnxruntime.so" };
    Err(format!("ONNX Runtime not found ({name} beside the program): {why}"))
}

fn set(shared: &Shared, state: State) {
    *shared.state.lock().unwrap() = state;
}

pub fn run(engine: Arc<crate::engine::Shared>) {
    let shared = &engine.detect;
    let mut environment: Option<Result<ort::environment::Environment, String>> = None;
    // The model with its key (model, file), or why it failed and when.
    let mut loaded: Option<((String, String), Result<model::Model, (String, Instant)>)> = None;
    let mut ms = 0.0f32;
    let mut logged = Instant::now();
    let mut trigger = crate::chime::Trigger::default();
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
    loop {
        let Some(picture) = shared.slot.take(&engine.shutdown) else { return };
        let settings = engine.config.lock().unwrap().detect.clone();
        if !settings.on {
            // A picture taken just before detection was turned off.
            loaded = None;
            *shared.found.lock().unwrap() = None;
            set(shared, State::Off);
            continue;
        }
        let environment = match environment.get_or_insert_with(runtime) {
            Ok(environment) => environment,
            Err(e) => {
                set(shared, State::Failed(e.clone()));
                continue;
            }
        };
        let key = (settings.model.trim().to_owned(), settings.file.trim().to_owned());
        // After a failure (no network, say) the model is tried again now and then.
        let retry = |r: &Result<model::Model, (String, Instant)>| r.as_ref().is_err_and(|(_, t)| t.elapsed() > Duration::from_secs(30));
        if loaded.as_ref().is_none_or(|(k, r)| *k != key || retry(r)) {
            set(shared, State::Loading);
            let mut progress = |file: &str, done: u64, total: u64| {
                set(shared, State::Downloading { file: file.to_owned(), done, total });
            };
            let result = hub::resolve(&key.0, &key.1, &mut progress)
                .and_then(|files| model::Model::load(environment, &files, threads));
            if let Err(e) = &result {
                log::warn!("detection: {e}");
                set(shared, State::Failed(e.clone()));
            }
            loaded = Some((key, result.map_err(|e| (e, Instant::now()))));
            ms = 0.0;
        }
        let Some((_, Ok(model))) = loaded.as_mut() else { continue };
        let started = Instant::now();
        match model.detect(&picture, settings.score / 100.0) {
            Ok(found) => {
                let took = started.elapsed().as_secs_f32() * 1000.0;
                ms = if ms == 0.0 { took } else { 0.8 * ms + 0.2 * took };
                let wanted = settings.wanted();
                let boxes = found
                    .into_iter()
                    .map(|d| (model.label(d.class), d))
                    .filter(|(label, _)| wanted.is_empty() || wanted.contains(&label.to_lowercase()))
                    .map(|(label, d)| Shown { rect: d.rect, label, score: d.score, colour: colour(d.class) })
                    .collect();
                let found = Found {
                    source: (picture.width, picture.height),
                    boxes,
                    at: Some(Instant::now()),
                    took: Duration::from_secs_f32(ms / 1000.0),
                };
                if logged.elapsed() >= Duration::from_secs(1) {
                    let names: Vec<String> = found.boxes.iter().map(paint::label_text).collect();
                    log::debug!("detection: {ms:.0} ms, {}", names.join(", "));
                    logged = Instant::now();
                }
                if settings.sound {
                    let mut names: Vec<&str> = found
                        .boxes
                        .iter()
                        .map(|b| b.label.as_str())
                        .filter(|l| crate::chime::listed(&settings.sound_classes, l))
                        .collect();
                    names.sort_unstable();
                    names.dedup();
                    trigger.pace(found.took);
                    if trigger.update(Instant::now(), names.iter().copied()) {
                        log::debug!("detection sound: {}", names.join(", "));
                        crate::chime::play(settings.sound_volume);
                    }
                }
                *shared.found.lock().unwrap() = Some(Arc::new(found));
                set(shared, State::Ready { classes: model.labels.len(), ms });
            }
            Err(e) => {
                log::warn!("detection: {e}");
                set(shared, State::Failed(e));
                // Not again on every picture.
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// The boxes to draw for a picture of `size`, if they are recent enough:
/// older ones would point at where things were. A slow model's boxes stay
/// until the next should be there.
pub fn fresh(found: Option<Arc<Found>>, size: (usize, usize)) -> Option<Arc<Found>> {
    let found = found?;
    (found.source == size && found.at.is_some_and(|t| t.elapsed() < (3 * found.took).max(Duration::from_secs(1)))).then_some(found)
}

/// Whether the decode thread should hand pictures over.
pub fn wanted(config: &crate::config::Config) -> bool {
    config.detect.on
}
