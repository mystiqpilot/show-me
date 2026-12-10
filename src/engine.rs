//! Everything that must keep running whether or not the window is drawn:
//! device handling, capture, the per-flight recording logic and streaming.
//!
//! Two threads: the capture thread reads frames and feeds the recorder, and
//! the decode thread turns the newest frame into pixels for the screen and
//! judges whether there is a live picture. Neither waits for the other or for
//! the user interface, so a slow screen never costs a recorded frame.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};

use crate::analysis;
use crate::chain::Tools;
use crate::capture::{self, DeviceInfo, Mode, PixFmt, RawFrame, ReadError, Stream};
use crate::config::{AutoRecord, Config, Container, Overlay, Quality};
use crate::decode::{self, Picture};
use crate::feed::{self, Feed};
use crate::i18n::tr;
use crate::ffmpeg::{self, AudioDevice, Encoder, Output, Sink, SinkEvent, Spec, StreamShape, VideoIn};
use crate::look::Tables;
use crate::overlay;
use crate::shader;
use crate::subtitles;
use crate::zoom;
use crate::signal::{Detector, Metrics};

/// Wait before a lost stream is started again: short, because a satellite
/// link's drop-outs are mostly seconds long.
const STREAM_RETRY: Duration = Duration::from_secs(2);

pub enum Cmd {
    ToggleRecord,
    Split,
    ToggleStream,
    /// Look for devices now (the menu was opened).
    Rescan,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum StreamState {
    #[default]
    Off,
    On {
        since: Instant,
    },
    /// The connection failed; a new attempt follows.
    Retrying,
}

#[derive(Clone, Debug)]
pub struct RecInfo {
    pub file: String,
    pub since: Instant,
}

/// What the window shows. Written by the engine, read by the UI.
#[derive(Clone, Default)]
pub struct Status {
    pub devices: Vec<DeviceInfo>,
    pub device: Option<DeviceInfo>,
    pub modes: Vec<Mode>,
    pub mode: Option<Mode>,
    /// Why there is no picture, in words for the user.
    pub message: String,
    pub fps: f32,
    pub recording: Option<RecInfo>,
    /// A recording was cut by the device going away and goes on in a new
    /// file once it is back.
    pub recording_waits: bool,
    pub stream: StreamState,
    pub signal_live: bool,
    pub metrics: Metrics,
    pub decode_ms: f32,
    /// Frames the recorder had to drop because ffmpeg could not keep up.
    pub dropped: u64,
    pub ffmpeg_found: bool,
    pub encoder: String,
    pub audio_devices: Vec<AudioDevice>,
    /// The files in the shaders folder.
    pub shaders: Vec<String>,
    pub toast: Option<(Instant, String)>,
}

pub struct VideoFrame {
    /// Shared with the stream's feed, which may still be reading it.
    pub picture: Arc<Picture>,
    /// When the frame was captured, for the latency readout.
    pub ts: Instant,
}

#[derive(Clone, Copy, Default)]
struct SignalState {
    generation: u64,
    live: bool,
    metrics: Metrics,
    decode_ms: f32,
}

/// Whether a stream server is set: an `rtmp://` or `rtmps://` address.
pub fn stream_url_ok(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("rtmps://") || url.starts_with("rtmp://")
}

pub struct Shared {
    pub status: Mutex<Status>,
    pub config: Mutex<Config>,
    /// Newest decoded picture; the UI takes it.
    pub picture: Mutex<Option<VideoFrame>>,
    /// Newest captured frame waiting for the decoder; older ones are replaced.
    raw: Mutex<Option<Arc<RawFrame>>>,
    raw_ready: Condvar,
    signal: Mutex<SignalState>,
    /// Outputs that take decoded pictures instead of the camera's frames.
    feeds: Mutex<Feeds>,
    /// The chosen custom effect once it compiled.
    pub shader: Mutex<Option<Arc<shader::Compiled>>>,
    /// The pointer for the effect's `iMouse`.
    pub mouse: Mutex<shader::Mouse>,
    /// What part of the picture the window shows (wheel zoom), for the
    /// stream and recordings that carry it.
    pub zoom: Mutex<zoom::Shown>,
    /// Pictures for the picture tools' statistics, and the newest statistics.
    pub analysis: analysis::Slot,
    pub stats: Mutex<Option<Arc<analysis::Stats>>>,
    /// Object detection: its pictures, boxes and state.
    pub detect: crate::detect::Shared,
    pub shutdown: AtomicBool,
}

#[derive(Default)]
struct Feeds {
    stream: Option<Feed>,
    record: Option<Feed>,
}

type Repaint = Arc<dyn Fn() + Send + Sync>;

pub struct Engine {
    pub shared: Arc<Shared>,
    tx: Sender<Cmd>,
    /// Disconnects when the capture thread has finished its files and ended.
    done: Receiver<()>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    /// `repaint` is called from the engine's threads whenever the window has
    /// something new to show.
    pub fn start(config: Config, repaint: impl Fn() + Send + Sync + 'static) -> Engine {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::default()),
            config: Mutex::new(config),
            picture: Mutex::new(None),
            raw: Mutex::new(None),
            raw_ready: Condvar::new(),
            signal: Mutex::new(SignalState::default()),
            feeds: Mutex::new(Feeds::default()),
            shader: Mutex::new(None),
            mouse: Mutex::new(shader::Mouse::default()),
            zoom: Mutex::new(zoom::Shown::Whole),
            analysis: analysis::Slot::default(),
            stats: Mutex::new(None),
            detect: crate::detect::Shared::default(),
            shutdown: AtomicBool::new(false),
        });
        let repaint: Repaint = Arc::new(repaint);
        let (tx, rx) = unbounded();

        let decoder = {
            let (shared, repaint) = (shared.clone(), repaint.clone());
            std::thread::Builder::new()
                .name("decode".into())
                .spawn(move || decode_loop(shared, repaint))
                .expect("spawn decode thread")
        };
        let (done_tx, done) = crossbeam_channel::bounded::<()>(0);
        let worker = {
            let (shared, repaint) = (shared.clone(), repaint.clone());
            std::thread::Builder::new()
                .name("capture".into())
                .spawn(move || {
                    Worker::new(shared, rx, repaint).run();
                    drop(done_tx);
                })
                .expect("spawn capture thread")
        };
        let analyser = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("analysis".into())
                .spawn(move || analysis::run(shared))
                .expect("spawn analysis thread")
        };
        let detector = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("detection".into())
                .spawn(move || crate::detect::run(shared))
                .expect("spawn detection thread")
        };
        Engine { shared, tx, done, threads: vec![worker, decoder, analyser, detector] }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    /// Changes the settings and saves them if anything changed.
    pub fn configure(&self, change: impl FnOnce(&mut Config)) {
        let mut config = self.shared.config.lock().unwrap();
        let before = config.clone();
        change(&mut config);
        if *config != before {
            config.save();
        }
    }

    /// Changes the settings at once without saving them, for a slider
    /// being dragged; `save_config` keeps them once it is let go.
    pub fn configure_live(&self, change: impl FnOnce(&mut Config)) {
        change(&mut self.shared.config.lock().unwrap());
    }

    pub fn save_config(&self) {
        self.shared.config.lock().unwrap().save();
    }

    /// Stops everything and waits until open recordings are complete files.
    pub fn shutdown(&mut self) {
        if self.threads.is_empty() {
            return;
        }
        self.shared.shutdown.store(true, Ordering::Relaxed);
        self.shared.raw_ready.notify_all();
        self.shared.analysis.wake();
        self.shared.detect.slot.wake();
        // Completing a file takes a moment. A capture driver stuck inside a
        // read, though, must not keep the app open for ever.
        let _ = self.done.recv_timeout(Duration::from_secs(40));
        for thread in self.threads.drain(..) {
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn decode_loop(shared: Arc<Shared>, repaint: Repaint) {
    let mut detector = Detector::default();
    let mut tables = Tables::new(Default::default());
    let mut generation = 0;
    let mut last_complaint: Option<Instant> = None;
    loop {
        let frame = {
            let mut slot = shared.raw.lock().unwrap();
            loop {
                if shared.shutdown.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(frame) = slot.take() {
                    break frame;
                }
                slot = shared.raw_ready.wait_timeout(slot, Duration::from_millis(200)).unwrap().0;
            }
        };
        if frame.generation != generation {
            generation = frame.generation;
            detector.reset();
        }
        let started = Instant::now();
        match decode::decode(&frame) {
            Ok(mut picture) => {
                let (grace, look, analyse, detect) = {
                    let config = shared.config.lock().unwrap();
                    (config.grace(), config.look, analysis::wanted(&config), crate::detect::wanted(&config))
                };
                // The detector judges the camera's picture, not the adjusted one.
                let (live, metrics) =
                    detector.push(&picture.pixels, picture.width, picture.height, frame.ts, grace);
                if tables.look() != look {
                    tables = Tables::new(look);
                }
                let picture = {
                    let mut feeds = shared.feeds.lock().unwrap();
                    let raw_wanted = feeds.record.as_ref().is_some_and(|f| f.wants(frame.ts));
                    if raw_wanted && !look.is_neutral() {
                        let raw = Arc::new(Picture {
                            width: picture.width,
                            height: picture.height,
                            pixels: picture.pixels.clone(),
                        });
                        feeds.record.as_mut().unwrap().give(raw, frame.ts);
                    }
                    tables.apply(&mut picture.pixels);
                    let picture = Arc::new(picture);
                    if raw_wanted && look.is_neutral() {
                        feeds.record.as_mut().unwrap().give(picture.clone(), frame.ts);
                    }
                    if let Some(feed) = feeds.stream.as_mut().filter(|f| f.wants(frame.ts)) {
                        feed.give(picture.clone(), frame.ts);
                    }
                    picture
                };
                if analyse {
                    shared.analysis.give(picture.clone());
                }
                if detect {
                    shared.detect.slot.give(picture.clone());
                }
                *shared.signal.lock().unwrap() = SignalState {
                    generation,
                    live,
                    metrics,
                    decode_ms: started.elapsed().as_secs_f32() * 1000.0,
                };
                *shared.picture.lock().unwrap() = Some(VideoFrame { picture, ts: frame.ts });
                repaint();
            }
            Err(e) => {
                // Damaged frames happen on weak USB links; say so once a while.
                if last_complaint.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                    log::warn!("frame not shown: {e:#}");
                    last_complaint = Some(Instant::now());
                }
            }
        }
    }
}

struct Open {
    stream: Stream,
    device: DeviceInfo,
    mode: Mode,
    /// The mode setting this device was opened with.
    wanted_mode: String,
    first_frame: Option<Instant>,
    last_frame: Instant,
    frames: u64,
    window_start: Instant,
    window_frames: u32,
    connect_handled: bool,
}

impl Open {
    /// Real frame rate since the device started, once there is enough to tell.
    fn measured_fps(&self) -> Option<f64> {
        let first = self.first_frame?;
        let span = self.last_frame.duration_since(first).as_secs_f64();
        (span >= 1.0 && self.frames > 10).then(|| (self.frames - 1) as f64 / span)
    }
}

struct Recording {
    sink: Sink,
    since: Instant,
    copy: bool,
    /// This recording is already the second try after an encoder failure.
    retried: bool,
    /// The OSD, the zoom or the user's images are painted into the frames: they come from the
    /// decoded pictures through a feed, not from the camera.
    fed: bool,
    /// Writes the OSD as a subtitle file next to the video; stops when dropped.
    _subtitles: Option<subtitles::Writer>,
}

struct Worker {
    shared: Arc<Shared>,
    rx: Receiver<Cmd>,
    repaint: Repaint,
    ffmpeg: Option<PathBuf>,
    probed_encoder: Arc<Mutex<Option<ffmpeg::Probed>>>,
    next_ffmpeg_look: Instant,
    hardware_failed: bool,
    events_tx: Sender<SinkEvent>,
    events_rx: Receiver<SinkEvent>,
    open: Option<Open>,
    generation: u64,
    rec: Option<Recording>,
    stream_wanted: bool,
    stream: Option<Sink>,
    /// The bitrate the running stream was started with.
    stream_kbps: u32,
    /// The stream's frame size: a device back in another size restarts it.
    stream_size: (u32, u32),
    /// A recording started by hand was cut by the device going away.
    resume_recording: bool,
    stream_retry_at: Instant,
    finishing: Vec<JoinHandle<()>>,
    next_scan: Instant,
    signal_was_live: bool,
    last_publish: Instant,
    /// The shader file last compiled: name, time changed, size.
    shader_seen: Option<(String, Option<std::time::SystemTime>, u64)>,
    shader_generation: u64,
    next_shader_look: Instant,
}

impl Worker {
    fn new(shared: Arc<Shared>, rx: Receiver<Cmd>, repaint: Repaint) -> Worker {
        let (events_tx, events_rx) = unbounded();
        let now = Instant::now();
        let mut worker = Worker {
            shared,
            rx,
            repaint,
            ffmpeg: None,
            probed_encoder: Arc::new(Mutex::new(None)),
            next_ffmpeg_look: now,
            hardware_failed: false,
            events_tx,
            events_rx,
            open: None,
            generation: 0,
            rec: None,
            stream_wanted: false,
            stream: None,
            stream_kbps: 0,
            stream_size: (0, 0),
            resume_recording: false,
            stream_retry_at: now,
            finishing: Vec::new(),
            next_scan: now,
            signal_was_live: false,
            last_publish: now,
            shader_seen: None,
            shader_generation: 0,
            next_shader_look: now,
        };
        if let Some(dir) = shader::dir() {
            shader::install_examples(&dir);
        }
        let config = worker.shared.config.lock().unwrap().clone();
        worker.look_for_ffmpeg(&config);
        if worker.ffmpeg.is_none() {
            log::warn!("ffmpeg not found: recording and streaming are off until it is");
        }
        worker
    }

    /// Looks for ffmpeg again every few seconds while there is none, so one
    /// put next to the app or installed while it runs is taken up at once.
    fn look_for_ffmpeg(&mut self, config: &Config) {
        if self.ffmpeg.is_some() || Instant::now() < self.next_ffmpeg_look {
            return;
        }
        self.next_ffmpeg_look = Instant::now() + Duration::from_secs(3);
        let Some(path) = ffmpeg::find(&config.ffmpeg) else { return };
        log::info!("using {}", path.display());
        // Both questions take a moment; ask them beside the video.
        let (probe_path, probed, shared) = (path.clone(), self.probed_encoder.clone(), self.shared.clone());
        let _ = std::thread::Builder::new().name("ffmpeg-probe".into()).spawn(move || {
            let audio = ffmpeg::list_audio(&probe_path);
            shared.status.lock().unwrap().audio_devices = audio;
            let found = ffmpeg::probe_encoders(&probe_path);
            log::info!(
                "H.264 encoder: {} for recording, {} for streaming",
                found.record.label(),
                found.stream.label()
            );
            *probed.lock().unwrap() = Some(found);
        });
        self.ffmpeg = Some(path);
        self.status(|s| s.ffmpeg_found = true);
        (self.repaint)();
    }

    fn run(mut self) {
        while !self.shared.shutdown.load(Ordering::Relaxed) {
            let config = self.shared.config.lock().unwrap().clone();
            self.handle_commands(&config);
            self.handle_sink_events();
            self.look_for_ffmpeg(&config);
            self.follow_selection(&config);
            self.watch_shader(&config);

            if self.open.is_none() {
                if Instant::now() >= self.next_scan {
                    self.scan_and_open(&config);
                    self.next_scan = Instant::now() + Duration::from_secs(1);
                } else {
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
            if let Some(open) = self.open.as_mut() {
                match open.stream.read() {
                    Ok(data) => self.on_frame(data),
                    Err(ReadError::Timeout) => {
                        if open.last_frame.elapsed() > Duration::from_secs(3) {
                            self.close_device(tr("The video device stopped sending pictures"));
                        }
                    }
                    Err(ReadError::Lost(e)) => {
                        log::info!("device lost: {e}");
                        self.close_device(tr("Video device disconnected"));
                    }
                }
            }
            self.tick(&config);
        }

        self.stop_recording();
        self.stop_stream();
        for handle in self.finishing.drain(..) {
            let _ = handle.join();
        }
        self.handle_sink_events();
    }

    fn handle_commands(&mut self, config: &Config) {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                Cmd::ToggleRecord => {
                    if self.rec.is_some() {
                        self.stop_recording();
                    } else if self.resume_recording && self.open.is_none() {
                        self.set_resume(false);
                        self.toast(tr("The recording will not go on when the device is back").into());
                    } else {
                        self.start_recording(config, false);
                    }
                }
                Cmd::Split => self.split(config),
                Cmd::ToggleStream => {
                    if self.stream_wanted {
                        self.stream_wanted = false;
                        self.stop_stream();
                        self.status(|s| s.stream = StreamState::Off);
                    } else {
                        self.stream_wanted = true;
                        self.stream_retry_at = Instant::now();
                    }
                }
                Cmd::Rescan => {
                    let devices = capture::list_devices();
                    self.status(|s| s.devices = devices);
                    self.refresh_audio();
                }
            }
        }
    }

    fn handle_sink_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                SinkEvent::Saved(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    log::info!("saved {}", path.display());
                    crate::platform::media_scan(&path);
                    self.toast(tr("Saved {name}").replace("{name}", &name));
                }
                SinkEvent::Failed { streaming: false, message } => {
                    log::warn!("recording failed: {message}");
                    self.toast(tr("Recording stopped: {why}").replace("{why}", &message));
                }
                SinkEvent::Failed { streaming: true, message } => {
                    log::warn!("stream failed: {message}");
                    self.toast(tr("Stream: {why}").replace("{why}", &message));
                }
            }
        }
    }

    fn refresh_audio(&self) {
        let Some(path) = self.ffmpeg.clone() else { return };
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new().name("audio-list".into()).spawn(move || {
            let audio = ffmpeg::list_audio(&path);
            shared.status.lock().unwrap().audio_devices = audio;
        });
    }

    /// Reopens the device when the user picked another device or mode.
    fn follow_selection(&mut self, config: &Config) {
        let Some(open) = &self.open else { return };
        let other_device = !config.device.is_empty() && config.device != open.device.name;
        if other_device || config.mode != open.wanted_mode {
            self.close_device("");
            self.next_scan = Instant::now();
        }
    }

    fn scan_and_open(&mut self, config: &Config) {
        let devices = capture::list_devices();
        let pick = choose_device(&devices, &config.device).cloned();
        let mut message = match (&pick, devices.is_empty()) {
            (None, true) => tr("No video device").to_owned(),
            (None, false) => tr("Waiting for “{name}”").replace("{name}", &config.device),
            _ => String::new(),
        };

        if let Some(device) = pick {
            match Stream::open(&device.id, &config.mode) {
                Ok((stream, modes, mode)) => {
                    log::info!("opened {} as {}", device.name, mode.key());
                    self.generation += 1;
                    let now = Instant::now();
                    self.open = Some(Open {
                        stream,
                        device: device.clone(),
                        mode,
                        wanted_mode: config.mode.clone(),
                        first_frame: None,
                        last_frame: now,
                        frames: 0,
                        window_start: now,
                        window_frames: 0,
                        connect_handled: false,
                    });
                    self.stream_retry_at = now;
                    // A stream kept up with the frozen picture goes on with
                    // the new one if it has the same size.
                    if self.stream.is_some() && self.stream_size != (mode.width & !1, mode.height & !1) {
                        self.stop_stream();
                    }
                    self.status(|s| {
                        s.device = Some(device);
                        s.modes = modes;
                        s.mode = Some(mode);
                        s.fps = 0.0;
                    });
                }
                Err(e) => message = format!("{}: {e:#}", device.name),
            }
        }
        self.status(|s| {
            s.devices = devices;
            s.message = message;
        });
        (self.repaint)();
    }

    /// The device went away (or another one was picked). A recording ends
    /// as a complete file; one started by hand goes on in a new file once a
    /// device is back. A stream stays up and shows the last picture, frozen.
    fn close_device(&mut self, message: &str) {
        let manual = self.shared.config.lock().unwrap().auto_record == AutoRecord::Off;
        if self.rec.is_some() && manual {
            self.set_resume(true);
        }
        self.stop_recording();
        self.open = None;
        *self.shared.raw.lock().unwrap() = None;
        *self.shared.picture.lock().unwrap() = None;
        let message = message.to_owned();
        self.status(|s| {
            s.device = None;
            s.modes.clear();
            s.mode = None;
            s.fps = 0.0;
            s.signal_live = false;
            s.message = message;
        });
        // Give the system a moment to remove the device node before looking again.
        self.next_scan = Instant::now() + Duration::from_millis(300);
        (self.repaint)();
    }

    fn on_frame(&mut self, data: Vec<u8>) {
        let now = Instant::now();
        let Some(open) = self.open.as_mut() else { return };
        let frame = Arc::new(RawFrame {
            fmt: open.mode.fmt,
            width: open.mode.width,
            height: open.mode.height,
            data,
            ts: now,
            generation: self.generation,
        });

        *self.shared.raw.lock().unwrap() = Some(frame.clone());
        self.shared.raw_ready.notify_one();

        open.frames += 1;
        open.last_frame = now;
        open.first_frame.get_or_insert(now);
        open.window_frames += 1;
        let window = now.duration_since(open.window_start);
        if window >= Duration::from_secs(1) {
            let fps = open.window_frames as f32 / window.as_secs_f32();
            open.window_start = now;
            open.window_frames = 0;
            self.status(|s| s.fps = fps);
        }

        // The stream, and a recording with the OSD or zoom burnt in, take decoded
        // pictures from the decode thread instead.
        if let Some(rec) = self.rec.as_ref().filter(|r| !r.fed) {
            rec.sink.push(&frame);
        }
    }

    /// The rules that run on their own: auto-record, time splits, recovery.
    fn tick(&mut self, config: &Config) {
        self.finishing.retain(|handle| !handle.is_finished());

        let signal = *self.shared.signal.lock().unwrap();
        let live = self.open.is_some() && signal.generation == self.generation && signal.live;
        if live != self.signal_was_live {
            self.signal_was_live = live;
            if config.auto_record == AutoRecord::Signal {
                if live && self.rec.is_none() {
                    self.start_recording(config, false);
                } else if !live && self.rec.is_some() {
                    self.stop_recording();
                }
            }
            self.status(|s| s.signal_live = live);
            (self.repaint)();
        }

        // "Record on connect" waits until the real frame rate is known.
        let mut connected = false;
        if let Some(open) = self.open.as_mut() {
            let settled = open.first_frame.is_some_and(|t| t.elapsed() >= Duration::from_millis(1200));
            if settled && !open.connect_handled {
                open.connect_handled = true;
                connected = true;
            }
        }
        let resume = self.resume_recording && config.auto_record == AutoRecord::Off;
        if connected && (config.auto_record == AutoRecord::Connect || resume) && self.rec.is_none() {
            self.start_recording(config, false);
        }
        if connected && self.resume_recording {
            self.set_resume(false);
        }

        if let Some(rec) = &self.rec {
            if !rec.sink.alive() {
                // ffmpeg gave up. If a hardware encoder failed right at the
                // start, try once more on the CPU.
                let early = rec.since.elapsed() < Duration::from_secs(8);
                let retry = early && !rec.retried && !rec.copy && rec.sink.encoder != Encoder::X264;
                self.stop_recording();
                if retry {
                    self.hardware_failed = true;
                    self.toast(tr("Hardware encoder failed, recording with x264").into());
                    self.start_recording(config, true);
                }
            } else if config.split_minutes > 0
                && rec.since.elapsed() >= Duration::from_secs(config.split_minutes as u64 * 60)
            {
                self.split(config);
            }
        }

        if self.stream_wanted {
            // A new bitrate takes a new connection: ffmpeg cannot change it
            // in a running stream.
            if self.stream.is_some() && self.stream_kbps != config.stream_kbps {
                self.stop_stream();
                self.stream_retry_at = Instant::now();
            }
            if self.stream.as_ref().is_some_and(|s| !s.alive()) {
                self.stop_stream();
                self.stream_retry_at = Instant::now() + STREAM_RETRY;
                self.status(|s| s.stream = StreamState::Retrying);
                (self.repaint)();
            }
            if self.stream.is_none() && self.open.is_some() && Instant::now() >= self.stream_retry_at {
                self.start_stream(config);
            }
        }

        if self.last_publish.elapsed() >= Duration::from_millis(250) {
            self.last_publish = Instant::now();
            let dropped = self.rec.as_ref().map(|r| r.sink.dropped()).unwrap_or(0)
                + self.stream.as_ref().map(|s| s.dropped()).unwrap_or(0);
            let encoder = self.encoder(config, false).label().to_owned();
            self.status(|s| {
                s.metrics = signal.metrics;
                s.decode_ms = signal.decode_ms;
                s.dropped = dropped;
                s.encoder = encoder;
            });
        }
    }

    fn encoder(&self, config: &Config, streaming: bool) -> Encoder {
        if self.hardware_failed {
            return Encoder::X264;
        }
        let probed = self.probed_encoder.lock().unwrap().map(|p| if streaming { p.stream } else { p.record });
        Encoder::from_config(&config.encoder).or(probed).unwrap_or(Encoder::X264)
    }

    fn video_in(&self) -> Option<VideoIn> {
        let open = self.open.as_ref()?;
        Some(VideoIn {
            fmt: open.mode.fmt,
            width: open.mode.width,
            height: open.mode.height,
            fps: snap_fps((open.mode.fps_num, open.mode.fps_den), open.measured_fps()),
        })
    }

    fn start_recording(&mut self, config: &Config, retried: bool) {
        let Some(ffmpeg) = self.ffmpeg.clone() else {
            self.toast(ffmpeg::missing().into());
            return;
        };
        let Some(video) = self.video_in() else {
            self.toast(tr("No video to record").into());
            return;
        };
        let dir = config.record_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.toast(tr("Cannot use {path}: {why}").replace("{path}", &dir.display().to_string()).replace("{why}", &e.to_string()));
            return;
        }

        let overlay = &config.overlay;
        // Burning the OSD in needs pictures with something to show on them.
        let burnt_in = overlay.in_recordings
            && overlay::scale(video.height as f32, &Overlay { show: true, ..overlay.clone() }).is_some()
            && !overlay::items(overlay, chrono::Local::now().naive_local()).is_empty();
        // The zoom is wanted in recordings: they then take the window's
        // pictures through a feed too, whether zoomed yet or not.
        let fed = burnt_in || config.zoom.in_recordings || !config.images.for_output(config.images.in_recordings).is_empty();
        let (width, height) = (video.width & !1, video.height & !1);
        let video = if fed { VideoIn { fmt: PixFmt::Nv12, width, height, ..video } } else { video };
        let copy = !fed && config.quality == Quality::Original && video.fmt == PixFmt::Mjpeg;
        let to_mp4 = !copy && config.container == Container::Mp4;
        let stem = free_name(&dir, &chrono::Local::now().format("FPV_%Y-%m-%d_%H-%M-%S").to_string());
        let file = format!("{stem}.{}", if to_mp4 { "mp4" } else { "mkv" });
        let fps = video.fps.0 as f64 / video.fps.1.max(1) as f64;
        let spec = Spec {
            video,
            audio: Some(config.audio.clone()).filter(|a| !a.is_empty()),
            encoder: self.encoder(config, false),
            output: Output::Record { path: dir.join(format!("{stem}.mkv")), copy, to_mp4 },
        };
        match Sink::spawn(&ffmpeg, spec, self.events_tx.clone()) {
            Ok(sink) => {
                let since = Instant::now();
                if fed {
                    let shared = self.shared.clone();
                    let feed = Feed::start(sink.feeder(), width, height, fps, true, move || {
                        let config = shared.config.lock().unwrap();
                        let mut overlay = config.overlay.clone();
                        overlay.show = burnt_in && overlay.in_recordings;
                        let zoom = if config.zoom.in_recordings { *shared.zoom.lock().unwrap() } else { zoom::Shown::Whole };
                        let images = config.images.for_output(config.images.in_recordings);
                        // Recordings keep the camera's picture: no effect.
                        feed::Inputs {
                            overlay,
                            tools: Default::default(),
                            stats: None,
                            shader: None,
                            mouse: shader::Mouse::default(),
                            zoom,
                            images,
                            boxes: None,
                        }
                    });
                    self.shared.feeds.lock().unwrap().record = Some(feed);
                }
                // A burnt-in OSD needs no subtitles on top.
                let subtitles = (overlay.subtitles && !burnt_in)
                    .then(|| {
                        let overlay = Overlay { show: true, ..overlay.clone() };
                        subtitles::start(dir.join(format!("{stem}.ass")), overlay, width as usize, height as usize)
                    })
                    .flatten();
                self.rec = Some(Recording { sink, since, copy, retried, fed, _subtitles: subtitles });
                self.status(|s| s.recording = Some(RecInfo { file, since }));
            }
            Err(e) => self.toast(tr("Cannot start ffmpeg: {why}").replace("{why}", &e.to_string())),
        }
        (self.repaint)();
    }

    fn stop_recording(&mut self) {
        if let Some(rec) = self.rec.take() {
            // The feed first: ffmpeg's input ends once nothing can feed it.
            self.shared.feeds.lock().unwrap().record = None;
            self.finishing.push(rec.sink.finish());
            self.status(|s| s.recording = None);
            (self.repaint)();
        }
    }

    /// Closes the current file and starts the next one. The new file takes
    /// the very next frame, so nothing is lost between the two.
    fn split(&mut self, config: &Config) {
        if let Some(old) = self.rec.take() {
            self.shared.feeds.lock().unwrap().record = None;
            self.start_recording(config, old.retried);
            self.finishing.push(old.sink.finish());
            if self.rec.is_none() {
                self.status(|s| s.recording = None);
            }
        }
    }

    fn start_stream(&mut self, config: &Config) {
        let give_up = |this: &mut Worker, text: &str| {
            this.stream_wanted = false;
            this.status(|s| s.stream = StreamState::Off);
            this.toast(text.to_owned());
        };
        let Some(ffmpeg) = self.ffmpeg.clone() else {
            return give_up(self, ffmpeg::missing());
        };
        let url = config.stream_url.trim();
        if !stream_url_ok(url) {
            return give_up(self, tr("Set the stream server first: Stream settings → Server and key…"));
        }
        let key = config.stream_key.trim();
        let url =
            if key.is_empty() { url.to_owned() } else { format!("{}/{key}", url.trim_end_matches('/')) };
        let Some(camera) = self.video_in() else { return };
        self.stream_kbps = config.stream_kbps;
        self.stream_size = (camera.width & !1, camera.height & !1);
        let shape = StreamShape::new(config.stream_kbps.clamp(300, 50_000));
        // The stream shows what the window shows: decoded pictures with the
        // picture adjustments, and the OSD painted in, at a whole fraction of
        // the camera's rate.
        let fps = ffmpeg::stream_rate(camera.fps, shape.max_fps);
        let (width, height) = (camera.width & !1, camera.height & !1);
        let spec = Spec {
            video: VideoIn { fmt: PixFmt::Nv12, width, height, fps },
            audio: Some(config.audio.clone()).filter(|a| !a.is_empty()),
            encoder: self.encoder(config, true),
            output: Output::Stream { url, shape },
        };
        match Sink::spawn(&ffmpeg, spec, self.events_tx.clone()) {
            Ok(sink) => {
                let since = sink.started;
                let shared = self.shared.clone();
                let rate = fps.0 as f64 / fps.1.max(1) as f64;
                let feed = Feed::start(sink.feeder(), width, height, rate, false, move || {
                    let mut overlay = shared.config.lock().unwrap().overlay.clone();
                    overlay.show = overlay.in_stream;
                    let (in_stream, images, tools) = {
                        let config = shared.config.lock().unwrap();
                        (config.zoom.in_stream, config.images.for_output(config.images.in_stream), Tools::of(&config))
                    };
                    let zoom = if in_stream { *shared.zoom.lock().unwrap() } else { zoom::Shown::Whole };
                    let shader = shared.shader.lock().unwrap().clone();
                    let mouse = *shared.mouse.lock().unwrap();
                    let stats = shared.stats.lock().unwrap().clone();
                    let boxes = {
                        let detect = &shared.config.lock().unwrap().detect;
                        detect.on && detect.in_stream
                    }
                    .then(|| shared.detect.found.lock().unwrap().clone())
                    .flatten();
                    feed::Inputs { overlay, tools, stats, shader, mouse, zoom, images, boxes }
                });
                self.shared.feeds.lock().unwrap().stream = Some(feed);
                self.stream = Some(sink);
                self.status(|s| s.stream = StreamState::On { since });
            }
            Err(e) => give_up(self, &tr("Cannot start ffmpeg: {why}").replace("{why}", &e.to_string())),
        }
        (self.repaint)();
    }

    fn set_resume(&mut self, on: bool) {
        self.resume_recording = on;
        self.status(|s| s.recording_waits = on);
    }

    fn stop_stream(&mut self) {
        if let Some(sink) = self.stream.take() {
            self.shared.feeds.lock().unwrap().stream = None;
            self.finishing.push(sink.finish());
        }
    }

    /// Keeps the list of shader files current and compiles the chosen one
    /// whenever it is picked or saved.
    fn watch_shader(&mut self, config: &Config) {
        let wanted = config.shader.trim();
        let picked = self.shader_seen.as_ref().map(|s| s.0.as_str()).unwrap_or("") != wanted;
        if !picked && Instant::now() < self.next_shader_look {
            return;
        }
        self.next_shader_look = Instant::now() + Duration::from_millis(700);
        let Some(dir) = shader::dir() else { return };
        let names = shader::list(&dir);
        if self.shared.status.lock().unwrap().shaders != names {
            self.status(|s| s.shaders = names);
        }
        if wanted.is_empty() {
            if self.shader_seen.take().is_some() {
                *self.shared.shader.lock().unwrap() = None;
            }
            return;
        }
        let path = dir.join(wanted);
        let meta = std::fs::metadata(&path);
        let seen = (wanted.to_owned(), meta.as_ref().ok().and_then(|m| m.modified().ok()), meta.map_or(0, |m| m.len()));
        if self.shader_seen.as_ref() == Some(&seen) {
            return;
        }
        self.shader_seen = Some(seen);
        let compiled = std::fs::read_to_string(&path)
            .map_err(|e| format!("{wanted}: {e}"))
            .and_then(|text| shader::compile(wanted, &text));
        match compiled {
            Ok(module) => {
                self.shader_generation += 1;
                let kind = shader::Kind::of(wanted).expect("compiled, so a shader file");
                let generation = self.shader_generation;
                *self.shared.shader.lock().unwrap() =
                    Some(Arc::new(shader::Compiled { name: wanted.to_owned(), kind, module, generation }));
                log::info!("shader {wanted} loaded");
            }
            Err(e) => {
                log::warn!("shader: {e}");
                *self.shared.shader.lock().unwrap() = None;
                self.toast(e);
            }
        }
        (self.repaint)();
    }

    fn status(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.shared.status.lock().unwrap());
    }

    fn toast(&self, text: String) {
        self.status(|s| s.toast = Some((Instant::now(), text)));
        (self.repaint)();
    }
}

/// The remembered device if it is connected. Without a remembered one, the
/// first device that does not look like a laptop's own webcam.
fn choose_device<'a>(devices: &'a [DeviceInfo], wanted: &str) -> Option<&'a DeviceInfo> {
    if !wanted.is_empty() {
        return devices.iter().find(|d| d.name == wanted);
    }
    devices.iter().find(|d| !looks_built_in(&d.name)).or(devices.first())
}

fn looks_built_in(name: &str) -> bool {
    let name = name.to_lowercase();
    ["integrated", "built-in", "builtin", "facetime", "ir camera", "hd webcam", "user facing", "easycamera"]
        .iter()
        .any(|word| name.contains(word))
}

/// Frame rate for the recording. Devices do not always deliver what they
/// announce (a PAL picture in a "30 fps" mode arrives at 25), so a measured
/// rate that clearly differs wins, rounded to a usual video rate.
fn snap_fps(nominal: (u32, u32), measured: Option<f64>) -> (u32, u32) {
    let announced = nominal.0 as f64 / nominal.1.max(1) as f64;
    let Some(measured) = measured else { return nominal };
    if (measured - announced).abs() / announced < 0.03 {
        return nominal;
    }
    const USUAL: [(u32, u32); 9] =
        [(15, 1), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1), (120, 1)];
    let value = |f: &(u32, u32)| f.0 as f64 / f.1 as f64;
    let nearest = USUAL
        .iter()
        .min_by(|a, b| (value(a) - measured).abs().total_cmp(&(value(b) - measured).abs()))
        .unwrap();
    if (value(nearest) - measured).abs() / measured < 0.03 {
        *nearest
    } else {
        ((measured.round() as u32).max(1), 1)
    }
}

/// A file name stem not yet used in `dir` by a recording of either type.
fn free_name(dir: &std::path::Path, stem: &str) -> String {
    let taken = |s: &str| ["mkv", "mp4"].iter().any(|ext| dir.join(format!("{s}.{ext}")).exists());
    if !taken(stem) {
        return stem.to_owned();
    }
    (2..).map(|n| format!("{stem}_{n}")).find(|s| !taken(s)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str) -> DeviceInfo {
        DeviceInfo { id: name.to_owned(), name: name.to_owned() }
    }

    #[test]
    fn remembered_device_is_waited_for_and_webcams_come_last() {
        let devices = [dev("Integrated Camera"), dev("USB2.0 PC CAMERA")];
        assert_eq!(choose_device(&devices, "").unwrap().name, "USB2.0 PC CAMERA");
        assert_eq!(choose_device(&devices, "Integrated Camera").unwrap().name, "Integrated Camera");
        assert!(choose_device(&devices, "ROTG01").is_none());
        assert_eq!(choose_device(&devices[..1], "").unwrap().name, "Integrated Camera");
    }

    #[test]
    fn recording_rate_follows_what_the_device_really_sends() {
        assert_eq!(snap_fps((30, 1), None), (30, 1));
        assert_eq!(snap_fps((30, 1), Some(29.97)), (30, 1));
        assert_eq!(snap_fps((30, 1), Some(25.02)), (25, 1));
        assert_eq!(snap_fps((60, 1), Some(59.9)), (60, 1));
        assert_eq!(snap_fps((60, 1), Some(30.1)), (30, 1));
        assert_eq!(snap_fps((30, 1), Some(10.2)), (10, 1));
    }

    #[test]
    fn file_names_do_not_collide() {
        let dir = std::env::temp_dir().join(format!("show-me-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "FPV_a"), "FPV_a");
        std::fs::write(dir.join("FPV_a.mp4"), b"x").unwrap();
        assert_eq!(free_name(&dir, "FPV_a"), "FPV_a_2");
        std::fs::write(dir.join("FPV_a_2.mkv"), b"x").unwrap();
        assert_eq!(free_name(&dir, "FPV_a"), "FPV_a_3");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
