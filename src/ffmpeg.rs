//! Recording and streaming through an `ffmpeg` child process.
//!
//! The app pipes the captured frames into ffmpeg's standard input and ffmpeg
//! does the encoding, muxing and network work. A stuck disk, encoder or
//! network connection can therefore never stall the live picture, and a
//! recording is finished by simply closing the pipe.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};

use crate::capture::{PixFmt, RawFrame};
use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    X264,
    Nvenc,
    Qsv,
    Amf,
    /// The phone's own encoder (Android).
    MediaCodec,
}

impl Encoder {
    pub fn label(self) -> &'static str {
        match self {
            Encoder::X264 => "x264 (CPU)",
            Encoder::Nvenc => "NVENC",
            Encoder::Qsv => "Quick Sync",
            Encoder::Amf => "AMF",
            Encoder::MediaCodec => "MediaCodec",
        }
    }

    pub fn from_config(name: &str) -> Option<Encoder> {
        match name.trim().to_ascii_lowercase().as_str() {
            "x264" | "cpu" => Some(Encoder::X264),
            "nvenc" => Some(Encoder::Nvenc),
            "qsv" => Some(Encoder::Qsv),
            "amf" => Some(Encoder::Amf),
            "mediacodec" => Some(Encoder::MediaCodec),
            _ => None,
        }
    }

    fn pix_fmt(self) -> &'static str {
        match self {
            Encoder::Qsv | Encoder::MediaCodec => "nv12",
            _ => "yuv420p",
        }
    }

    /// Constant quality, for files.
    fn quality_args(self) -> Vec<&'static str> {
        match self {
            Encoder::X264 => vec!["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"],
            Encoder::Nvenc => {
                vec!["-c:v", "h264_nvenc", "-preset", "p4", "-rc", "vbr", "-cq", "23", "-b:v", "0"]
            }
            Encoder::Qsv => vec!["-c:v", "h264_qsv", "-preset", "veryfast", "-global_quality", "23"],
            Encoder::Amf => {
                vec!["-c:v", "h264_amf", "-quality", "balanced", "-rc", "cqp", "-qp_i", "22", "-qp_p", "24"]
            }
            // Phone encoders have no quality mode in common; a generous
            // bitrate does for a recording.
            Encoder::MediaCodec => vec!["-c:v", "h264_mediacodec", "-b:v", "10M"],
        }
    }

    /// Constant bitrate, for live streams.
    ///
    /// Always Constrained Baseline without B-frames: services that play the
    /// stream to viewers over WebRTC pass the H.264 through as it is, and
    /// WebRTC players cannot show B-frames (the picture stutters or stays
    /// black). Hardware encoders add B-frames by default (NVENC: two of every
    /// three frames). Every RTMP service accepts this profile.
    fn bitrate_args(self, shape: &StreamShape) -> Vec<String> {
        let kbps = shape.kbps;
        let mut args: Vec<String> = match self {
            Encoder::X264 => {
                vec!["-c:v", "libx264", "-preset", shape.preset, "-tune", "zerolatency", "-profile:v", "baseline"]
            }
            Encoder::Nvenc => {
                vec![
                    "-c:v",
                    "h264_nvenc",
                    "-preset",
                    "p4",
                    "-rc",
                    "cbr",
                    "-profile:v",
                    "baseline",
                    "-bf",
                    "0",
                ]
            }
            Encoder::Qsv => {
                vec!["-c:v", "h264_qsv", "-preset", "veryfast", "-profile:v", "baseline", "-bf", "0"]
            }
            Encoder::Amf => vec![
                "-c:v",
                "h264_amf",
                "-quality",
                "balanced",
                "-rc",
                "cbr",
                "-profile:v",
                "constrained_baseline",
                "-bf",
                "0",
            ],
            Encoder::MediaCodec => vec!["-c:v", "h264_mediacodec", "-profile:v", "baseline", "-bf", "0"],
        }
        .into_iter()
        .map(String::from)
        .collect();
        args.extend([
            "-b:v".into(),
            format!("{kbps}k"),
            "-maxrate".into(),
            format!("{kbps}k"),
            "-bufsize".into(),
            format!("{}k", ((kbps as f64 * shape.vbv_secs).round() as u32).max(1)),
        ]);
        args
    }
}

#[derive(Clone, Debug)]
pub struct VideoIn {
    pub fmt: PixFmt,
    pub width: u32,
    pub height: u32,
    /// Frame rate of the output as a fraction.
    pub fps: (u32, u32),
}

impl VideoIn {
    fn fps_f64(&self) -> f64 {
        self.fps.0 as f64 / self.fps.1.max(1) as f64
    }
}

#[derive(Clone, Debug)]
pub enum Output {
    /// `path` is the Matroska file written while recording. With `to_mp4` it
    /// is rewritten as MP4 once it is complete.
    Record {
        path: PathBuf,
        copy: bool,
        to_mp4: bool,
    },
    Stream {
        url: String,
        shape: StreamShape,
    },
}

/// Everything besides the encoder that shapes a live stream. The app's
/// values come from `StreamShape::new`; the stream lab varies each of them.
#[derive(Clone, Debug)]
pub struct StreamShape {
    pub kbps: u32,
    /// Taller pictures are scaled down to this height; 0 sends the camera's size.
    pub max_height: u32,
    /// Faster cameras are streamed at a half, a quarter… of their rate, to
    /// stay at or below this; 0 sends every frame.
    pub max_fps: f64,
    pub keyframe_secs: f64,
    /// The encoder's rate buffer (VBV) in seconds at the bitrate: how far a
    /// moment of busy picture may overshoot the average.
    pub vbv_secs: f64,
    /// x264 speed preset; hardware encoders keep their own.
    pub preset: &'static str,
    pub audio_kbps: u32,
    /// Frames ffmpeg may hold on its input while the encoder or the network is busy.
    pub input_queue: u32,
    /// Frames the app queues for ffmpeg; 0 sizes the queue as for a recording.
    pub app_queue: usize,
    /// Socket send buffer in bytes; 0 leaves it to the system.
    pub send_buffer: u32,
    /// A connection whose writes stall this long is given up (and retried); 0 never.
    pub stall_timeout_secs: u32,
    /// Frames get the time ffmpeg reads them instead of counted times, so a
    /// gap in the input stays a gap in the stream.
    pub wallclock: bool,
    /// Smooths moving noise (analog video) before encoding, so the bits go
    /// to the picture rather than to the snow.
    pub denoise: bool,
}

impl StreamShape {
    /// The stream as the stream lab found best for a satellite uplink where
    /// the link's rate swings and drops out ("no freezes first"): 720p at
    /// most 30 fps, a short rate buffer, and queues of a few frames, so that a
    /// slow moment drops frames instead of building up seconds of delay, and
    /// a stalled connection is given up and made anew within seconds.
    /// Measurements: the stream lab's report (`tools/streamlab`).
    pub fn new(kbps: u32) -> StreamShape {
        StreamShape {
            kbps,
            max_height: 720,
            max_fps: 30.0,
            keyframe_secs: 2.0,
            vbv_secs: 1.0,
            preset: "veryfast",
            audio_kbps: 128,
            input_queue: 4,
            app_queue: 4,
            send_buffer: 128 * 1024,
            stall_timeout_secs: 5,
            wallclock: false,
            denoise: false,
        }
    }
}

/// The camera's rate halved until it is at most `max` (0: no limit), so
/// that every streamed frame is a whole captured frame.
pub fn stream_rate(camera: (u32, u32), max: f64) -> (u32, u32) {
    let (num, mut den) = (camera.0, camera.1.max(1));
    while max > 0.0 && num as f64 / den as f64 > max + 0.5 {
        den *= 2;
    }
    (num, den)
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub video: VideoIn,
    /// Audio input as `list_audio` names it; `None` records no sound.
    pub audio: Option<String>,
    pub encoder: Encoder,
    pub output: Output,
}

pub fn build_args(spec: &Spec) -> Vec<String> {
    let v = &spec.video;
    let rate = format!("{}/{}", v.fps.0, v.fps.1.max(1));
    let mut a: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));

    let shape = match &spec.output {
        Output::Stream { shape, .. } => Some(shape),
        Output::Record { .. } => None,
    };
    push(&["-hide_banner", "-loglevel", "warning", "-nostats", "-y"]);
    push(&["-thread_queue_size", &shape.map_or(512, |s| s.input_queue).to_string()]);
    if shape.is_some_and(|s| s.wallclock) {
        push(&["-use_wallclock_as_timestamps", "1"]);
    }
    match v.fmt.ffmpeg_pix_fmt() {
        None => push(&["-f", "mjpeg", "-framerate", &rate, "-i", "pipe:0"]),
        Some(pix) => push(&[
            "-f",
            "rawvideo",
            "-pixel_format",
            pix,
            "-video_size",
            &format!("{}x{}", v.width, v.height),
            "-framerate",
            &rate,
            "-i",
            "pipe:0",
        ]),
    }

    let streaming = matches!(spec.output, Output::Stream { .. });
    let has_audio = match &spec.audio {
        Some(device) => {
            push(&["-thread_queue_size", "1024"]);
            if cfg!(windows) {
                push(&["-f", "dshow", "-audio_buffer_size", "50", "-i", &format!("audio={device}")]);
            } else {
                push(&["-f", "pulse", "-i", device]);
            }
            true
        }
        // Streaming services expect an audio track, so send silence.
        None if streaming => {
            push(&["-f", "lavfi", "-i", "anullsrc=channel_layout=stereo:sample_rate=44100"]);
            true
        }
        None => false,
    };

    push(&["-map", "0:v:0"]);
    if has_audio {
        push(&["-map", "1:a:0"]);
    }

    let key_secs = shape.map_or(2.0, |s| s.keyframe_secs);
    let keyframes = ((v.fps_f64() * key_secs).round() as u32).max(1).to_string();
    match &spec.output {
        Output::Record { copy: true, .. } => push(&["-c:v", "copy"]),
        Output::Record { .. } => {
            push(&spec.encoder.quality_args());
            push(&["-pix_fmt", spec.encoder.pix_fmt(), "-g", &keyframes]);
        }
        Output::Stream { shape, .. } => {
            let mut filters = Vec::new();
            if shape.denoise {
                filters.push("hqdn3d".to_owned());
            }
            if shape.max_height > 0 && v.height > shape.max_height {
                filters.push(format!("scale=-2:{}", shape.max_height));
            }
            if !filters.is_empty() {
                push(&["-vf", &filters.join(",")]);
            }
            let args = spec.encoder.bitrate_args(shape);
            push(&args.iter().map(String::as_str).collect::<Vec<_>>());
            push(&["-pix_fmt", spec.encoder.pix_fmt(), "-g", &keyframes]);
            if shape.wallclock {
                push(&["-fps_mode", "passthrough"]);
            }
        }
    }
    if has_audio {
        let audio_kbps = format!("{}k", shape.map_or(128, |s| s.audio_kbps));
        push(&["-c:a", "aac", "-b:a", &audio_kbps, "-ar", "44100", "-shortest"]);
    }

    match &spec.output {
        Output::Record { path, .. } => {
            push(&["-f", "matroska", "-flush_packets", "1"]);
            a.push(path.to_string_lossy().into_owned());
        }
        Output::Stream { url, shape } => {
            if shape.send_buffer > 0 {
                push(&["-send_buffer_size", &shape.send_buffer.to_string()]);
            }
            if shape.stall_timeout_secs > 0 {
                // Not "-timeout": for RTMP that one means listening.
                push(&["-rw_timeout", &(shape.stall_timeout_secs as u64 * 1_000_000).to_string()]);
            }
            push(&["-f", "flv", "-flvflags", "no_duration_filesize"]);
            a.push(url.clone());
        }
    }
    a
}

/// Decides how many times each frame is written so the output keeps a
/// constant frame rate in step with the wall clock: a late frame is repeated,
/// an early one is left out.
pub struct Pacer {
    fps: f64,
    start: Option<Instant>,
    written: u64,
}

impl Pacer {
    pub fn new(fps: f64) -> Self {
        Pacer { fps: fps.max(1.0), start: None, written: 0 }
    }

    pub fn copies(&mut self, ts: Instant) -> u32 {
        let start = *self.start.get_or_insert(ts);
        let due = (ts.saturating_duration_since(start).as_secs_f64() * self.fps).round() as u64 + 1;
        if due <= self.written {
            return 0;
        }
        let mut copies = due - self.written;
        if copies > self.fps.ceil() as u64 {
            // A gap of more than a second (the device stalled): do not fill
            // it with repeats, carry on from here.
            copies = 1;
        }
        self.written = due;
        copies as u32
    }
}

pub enum SinkEvent {
    Saved(PathBuf),
    Failed { streaming: bool, message: String },
}

struct Shared {
    alive: AtomicBool,
    dropped: AtomicU64,
}

/// One running ffmpeg with its feeding thread.
pub struct Sink {
    tx: Sender<Arc<RawFrame>>,
    shared: Arc<Shared>,
    join: JoinHandle<()>,
    pub started: Instant,
    pub encoder: Encoder,
}

impl Sink {
    pub fn spawn(ffmpeg: &Path, spec: Spec, events: Sender<SinkEvent>) -> std::io::Result<Sink> {
        let args = build_args(&spec);
        log::info!("ffmpeg {}", redact(&args).join(" "));
        let mut child = command(ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let tail = spawn_stderr_tail(&mut child);

        // Hold about 100 MB of frames at most while ffmpeg is busy.
        let frame_bytes = spec
            .video
            .fmt
            .frame_bytes(spec.video.width, spec.video.height)
            .unwrap_or(spec.video.width as usize * spec.video.height as usize / 4)
            .max(1);
        let capacity = match &spec.output {
            Output::Stream { shape, .. } if shape.app_queue > 0 => shape.app_queue,
            _ => (100_000_000 / frame_bytes).clamp(4, 120),
        };
        let (tx, rx) = bounded(capacity);

        let shared = Arc::new(Shared { alive: AtomicBool::new(true), dropped: AtomicU64::new(0) });
        let encoder = spec.encoder;
        let ffmpeg = ffmpeg.to_path_buf();
        let thread_shared = shared.clone();
        let join = std::thread::Builder::new()
            .name("ffmpeg-feed".into())
            .spawn(move || feed(child, stdin, rx, spec, thread_shared, events, tail, ffmpeg))?;
        Ok(Sink { tx, shared, join, started: Instant::now(), encoder })
    }

    /// Never blocks: if ffmpeg cannot keep up the frame is dropped and counted.
    pub fn push(&self, frame: &Arc<RawFrame>) {
        self.feeder().push(frame);
    }

    /// A handle another thread can push frames through. ffmpeg's input ends
    /// once the sink is finished and every feeder is dropped.
    pub fn feeder(&self) -> Feeder {
        Feeder { tx: self.tx.clone(), shared: self.shared.clone() }
    }

    /// False once ffmpeg has stopped taking frames.
    pub fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Relaxed)
    }

    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Ends the input. ffmpeg completes the file in the background; the
    /// returned handle finishes when that is done.
    pub fn finish(self) -> JoinHandle<()> {
        drop(self.tx);
        self.join
    }
}

#[derive(Clone)]
pub struct Feeder {
    tx: Sender<Arc<RawFrame>>,
    shared: Arc<Shared>,
}

impl Feeder {
    /// Never blocks: if ffmpeg cannot keep up the frame is dropped and counted.
    pub fn push(&self, frame: &Arc<RawFrame>) {
        match self.tx.try_send(frame.clone()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn feed(
    mut child: Child,
    stdin: std::process::ChildStdin,
    rx: Receiver<Arc<RawFrame>>,
    spec: Spec,
    shared: Arc<Shared>,
    events: Sender<SinkEvent>,
    tail: Arc<Mutex<VecDeque<String>>>,
    ffmpeg: PathBuf,
) {
    let mut stdin = Some(stdin);
    let mut pacer = Pacer::new(spec.video.fps_f64());
    let exact = spec.video.fmt.frame_bytes(spec.video.width, spec.video.height);
    let mut broken = false;

    for frame in rx.iter() {
        let data = match exact {
            // ffmpeg reads raw video as fixed-size frames: one short frame
            // would shift every later one.
            Some(n) if frame.data.len() < n => continue,
            Some(n) => &frame.data[..n],
            None => &frame.data[..],
        };
        let pipe = stdin.as_mut().expect("open until the loop ends");
        for _ in 0..pacer.copies(frame.ts) {
            if pipe.write_all(data).is_err() {
                broken = true;
                break;
            }
        }
        if broken {
            break;
        }
    }
    if broken {
        shared.alive.store(false, Ordering::Relaxed);
    }
    drop(rx);
    drop(stdin.take()); // end of input: ffmpeg writes the file trailer and exits

    let status = wait_timeout(&mut child, Duration::from_secs(20));
    shared.alive.store(false, Ordering::Relaxed);
    let ok = !broken && status.is_some_and(|s| s.success());
    let streaming = matches!(spec.output, Output::Stream { .. });

    if !ok {
        let message =
            tail.lock().unwrap().back().cloned().unwrap_or_else(|| "ffmpeg stopped unexpectedly".into());
        let _ = events.send(SinkEvent::Failed { streaming, message });
    }
    if let Output::Record { path, to_mp4, .. } = &spec.output {
        // After a failed start the file holds a header at most: not worth keeping.
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let has_data = if ok { size > 0 } else { size > 8 * 1024 };
        if !has_data {
            let _ = std::fs::remove_file(path);
            // Its OSD subtitle file, if one was written.
            let _ = std::fs::remove_file(path.with_extension("ass"));
        } else if ok && *to_mp4 {
            let _ = events.send(SinkEvent::Saved(remux_to_mp4(&ffmpeg, path)));
        } else {
            // Also after a failure: what was written so far still plays.
            let _ = events.send(SinkEvent::Saved(path.clone()));
        }
    }
}

/// Rewrites the finished Matroska file as a plain MP4 without re-encoding.
/// Returns the file that exists afterwards.
fn remux_to_mp4(ffmpeg: &Path, mkv: &Path) -> PathBuf {
    let mp4 = mkv.with_extension("mp4");
    let result = command(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(mkv)
        .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"])
        .arg(&mp4)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let good =
        result.is_ok_and(|s| s.success()) && std::fs::metadata(&mp4).map(|m| m.len() > 0).unwrap_or(false);
    if good {
        let _ = std::fs::remove_file(mkv);
        mp4
    } else {
        log::warn!("could not convert {} to MP4, keeping the MKV", mkv.display());
        let _ = std::fs::remove_file(&mp4);
        mkv.to_path_buf()
    }
}

fn wait_timeout(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Keeps the last lines ffmpeg printed, for error messages.
fn spawn_stderr_tail(child: &mut Child) -> Arc<Mutex<VecDeque<String>>> {
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = tail.clone();
        let _ = std::thread::Builder::new().name("ffmpeg-log".into()).spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let line = line.trim().to_owned();
                if line.is_empty() {
                    continue;
                }
                log::debug!("ffmpeg: {line}");
                let mut tail = tail.lock().unwrap();
                if tail.len() >= 12 {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
        });
    }
    tail
}

/// The stream key is part of the URL; keep it out of the log.
fn redact(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|a| {
            if a.starts_with("rtmp://") || a.starts_with("rtmps://") {
                match a.rfind('/') {
                    Some(i) if i > 8 => format!("{}/<key>", &a[..i]),
                    _ => a.clone(),
                }
            } else {
                a.clone()
            }
        })
        .collect()
}

fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// What to tell the user when no ffmpeg was found.
pub fn missing() -> &'static str {
    if cfg!(windows) {
        tr("ffmpeg not found: put ffmpeg.exe next to the app or install it (winget install ffmpeg)")
    } else {
        tr("ffmpeg not found: install ffmpeg")
    }
}

/// Looks for ffmpeg: `SHOWME_FFMPEG`, the `ffmpeg` key of the settings file
/// (a file or a folder), beside the app (also an unpacked ffmpeg archive
/// there), on the PATH, and on Windows also on the PATH as it is saved now
/// and where winget, Scoop and Chocolatey put it.
pub fn find(configured: &str) -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut places: Vec<PathBuf> = Vec::new();
    let mut given = |p: PathBuf| places.push(if p.is_dir() { p.join(name) } else { p });
    if let Some(p) = std::env::var_os("SHOWME_FFMPEG").filter(|p| !p.is_empty()) {
        given(PathBuf::from(p));
    }
    if !configured.trim().is_empty() {
        given(PathBuf::from(configured.trim()));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        places.push(dir.join(name));
        places.extend(unpacked(&dir, name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        places.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    #[cfg(windows)]
    places.extend(windows_places(name));
    places.into_iter().find(|p| p.is_file())
}

/// `name` inside folders of `dir` whose name contains "ffmpeg", as an
/// unpacked ffmpeg archive lays it out: `ffmpeg/ffmpeg.exe`,
/// `ffmpeg-8.0-full_build/bin/ffmpeg.exe`, `ffmpeg/ffmpeg-8.0/bin/ffmpeg.exe`.
/// Newer versions sort first.
fn unpacked(dir: &Path, name: &str) -> Vec<PathBuf> {
    let subdirs = |dir: &Path, only_ffmpeg: bool| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !only_ffmpeg || e.file_name().to_string_lossy().to_lowercase().contains("ffmpeg"))
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        found.sort_by(|a, b| b.cmp(a));
        found
    };
    let mut places = Vec::new();
    for sub in subdirs(dir, true) {
        places.push(sub.join(name));
        places.push(sub.join("bin").join(name));
        for inner in subdirs(&sub, false) {
            places.push(inner.join(name));
            places.push(inner.join("bin").join(name));
        }
    }
    places
}

/// Replaces `%NAME%` with the environment variable's value, as Windows does
/// for PATH entries saved in the registry. Unknown names stay as they are.
#[cfg_attr(not(windows), allow(dead_code))]
fn expand_env(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => match std::env::var(&after[..end]) {
                Ok(value) => {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                Err(_) => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Windows places beyond the app's own PATH.
///
/// The PATH a program gets is the one its parent had when it started. After
/// `winget install ffmpeg` that is stale in the terminal it ran in and in
/// whatever that terminal starts, so the PATH saved in the registry is read
/// too, and the folders the installers use are looked at directly.
#[cfg(windows)]
fn windows_places(name: &str) -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut places = Vec::new();
    let saved = [
        registry_string(HKEY_CURRENT_USER, "Environment", "Path"),
        registry_string(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            "Path",
        ),
    ];
    for path in saved.into_iter().flatten() {
        places.extend(std::env::split_paths(&expand_env(&path)).map(|dir| dir.join(name)));
    }
    let env_dir = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    // winget: a link per program in `Links`, the unpacked archive in `Packages`.
    if let Some(local) = env_dir("LOCALAPPDATA") {
        let winget = local.join("Microsoft").join("WinGet");
        places.push(winget.join("Links").join(name));
        places.extend(unpacked(&winget.join("Packages"), name));
    }
    if let Some(programs) = env_dir("ProgramFiles") {
        places.push(programs.join("WinGet").join("Links").join(name));
        places.extend(unpacked(&programs.join("WinGet").join("Packages"), name));
        places.extend(unpacked(&programs, name));
    }
    if let Some(home) = env_dir("USERPROFILE") {
        places.push(home.join("scoop").join("shims").join(name));
    }
    if let Some(data) = env_dir("ProgramData") {
        places.push(data.join("chocolatey").join("bin").join(name));
    }
    if let Some(drive) = env_dir("SystemDrive") {
        places.extend(unpacked(&drive.join("\\"), name));
    }
    places
}

/// A string value from the registry, without expanding `%NAME%`.
#[cfg(windows)]
fn registry_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    key: &str,
    value: &str,
) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };

    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(key), wide(value));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    let mut bytes = 0u32;
    // SAFETY: the names are NUL-terminated UTF-16; the first call only asks
    // for the size, the second writes at most `bytes` into `buf`.
    unsafe {
        let status = RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes,
        );
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; bytes as usize / 2 + 2];
        let mut bytes = (buf.len() * 2) as u32;
        let status = RegGetValueW(
            root,
            key.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        );
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn run_quiet(ffmpeg: &Path, args: &[&str], limit: Duration) -> Option<(bool, String)> {
    let mut child = command(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let mut stderr = child.stderr.take()?;
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr, &mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let status = wait_timeout(&mut child, limit);
    let text = out.join().unwrap_or_default() + &err.join().unwrap_or_default();
    Some((status.is_some_and(|s| s.success()), text))
}

/// The H.264 encoder found to work for each use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probed {
    pub record: Encoder,
    pub stream: Encoder,
}

/// Finds a hardware H.264 encoder that really works on this machine by
/// encoding a few frames with it, once with the recording settings and once
/// with the streaming ones (not every chip can do Baseline). Falls back to
/// x264.
pub fn probe_encoders(ffmpeg: &Path) -> Probed {
    let candidates: &[Encoder] = if cfg!(target_os = "android") {
        &[Encoder::MediaCodec]
    } else if cfg!(windows) {
        &[Encoder::Nvenc, Encoder::Qsv, Encoder::Amf]
    } else {
        &[Encoder::Nvenc, Encoder::Qsv]
    };
    let first_working = |settings: &dyn Fn(Encoder) -> Vec<String>| {
        candidates.iter().copied().find(|&e| encoder_works(ffmpeg, e, &settings(e))).unwrap_or(Encoder::X264)
    };
    let record = first_working(&|e| e.quality_args().into_iter().map(String::from).collect());
    let stream = if record == Encoder::X264 {
        Encoder::X264 // no hardware encoder works at all
    } else {
        first_working(&|e| e.bitrate_args(&StreamShape::new(2500)))
    };
    Probed { record, stream }
}

fn encoder_works(ffmpeg: &Path, encoder: Encoder, settings: &[String]) -> bool {
    // The test writes a real Matroska file and looks at its size: an encoder
    // can start fine and still deliver nothing (seen with Android's software
    // encoder), and ffmpeg then exits without an error.
    let file = std::env::temp_dir().join(format!("show-me-encoder-test-{}.mkv", std::process::id()));
    let out = file.to_string_lossy().into_owned();
    let mut args = vec![
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=1280x720:rate=30",
        "-frames:v",
        "15",
    ];
    args.extend(settings.iter().map(String::as_str));
    args.extend(["-pix_fmt", encoder.pix_fmt(), "-g", "60", "-f", "matroska", &out]);
    let ran = run_quiet(ffmpeg, &args, Duration::from_secs(10)).is_some_and(|(ok, _)| ok);
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let _ = std::fs::remove_file(&file);
    ran && size > 8 * 1024
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// What ffmpeg opens.
    pub id: String,
    /// What the menu shows.
    pub label: String,
}

/// Audio inputs as ffmpeg sees them.
pub fn list_audio(ffmpeg: &Path) -> Vec<AudioDevice> {
    if cfg!(target_os = "android") {
        return Vec::new(); // the bundled ffmpeg has no audio input there
    }
    let limit = Duration::from_secs(5);
    if cfg!(windows) {
        let args = ["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"];
        run_quiet(ffmpeg, &args, limit).map(|(_, text)| parse_dshow_audio(&text)).unwrap_or_default()
    } else {
        let args = ["-hide_banner", "-sources", "pulse"];
        run_quiet(ffmpeg, &args, limit).map(|(_, text)| parse_pulse_sources(&text)).unwrap_or_default()
    }
}

/// Lines look like `  * alsa_input.usb-xyz.analog-stereo [USB Audio Analog Stereo]`.
fn parse_pulse_sources(text: &str) -> Vec<AudioDevice> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches('*').trim();
            let (id, rest) = line.split_once(" [")?;
            let label = rest.strip_suffix(']')?;
            // Monitors record what the PC plays, not an input.
            if id.contains(' ') || id.ends_with(".monitor") {
                return None;
            }
            Some(AudioDevice { id: id.to_owned(), label: label.to_owned() })
        })
        .collect()
}

/// Lines look like `[dshow @ 0000] "Microphone (USB Audio)" (audio)`.
fn parse_dshow_audio(text: &str) -> Vec<AudioDevice> {
    text.lines()
        .filter(|line| line.trim_end().ends_with("(audio)"))
        .filter_map(|line| {
            let start = line.find('"')? + 1;
            let end = line.rfind('"')?;
            (end > start).then(|| line[start..end].to_owned())
        })
        .map(|name| AudioDevice { id: name.clone(), label: name })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_rate_halves_fast_cameras() {
        assert_eq!(stream_rate((60, 1), 30.0), (60, 2));
        assert_eq!(stream_rate((60000, 1001), 30.0), (60000, 2002));
        assert_eq!(stream_rate((50, 1), 30.0), (50, 2));
        assert_eq!(stream_rate((120, 1), 30.0), (120, 4));
        assert_eq!(stream_rate((30, 1), 30.0), (30, 1));
        assert_eq!(stream_rate((25, 1), 30.0), (25, 1));
        assert_eq!(stream_rate((60, 1), 0.0), (60, 1));
    }

    fn video(fmt: PixFmt) -> VideoIn {
        VideoIn { fmt, width: 1280, height: 720, fps: (30, 1) }
    }

    fn joined(spec: &Spec) -> String {
        build_args(spec).join(" ")
    }

    #[test]
    fn h264_recording_of_an_mjpeg_camera() {
        let args = joined(&Spec {
            video: video(PixFmt::Mjpeg),
            audio: None,
            encoder: Encoder::X264,
            output: Output::Record { path: "/tmp/a.mkv".into(), copy: false, to_mp4: true },
        });
        assert!(args.contains("-f mjpeg -framerate 30/1 -i pipe:0"), "{args}");
        assert!(args.contains("-c:v libx264 -preset veryfast -crf 20 -pix_fmt yuv420p -g 60"), "{args}");
        assert!(!args.contains("-c:a"), "{args}");
        assert!(args.ends_with("-f matroska -flush_packets 1 /tmp/a.mkv"), "{args}");
    }

    #[test]
    fn original_quality_copies_the_camera_stream() {
        let args = joined(&Spec {
            video: video(PixFmt::Mjpeg),
            audio: None,
            encoder: Encoder::Nvenc,
            output: Output::Record { path: "a.mkv".into(), copy: true, to_mp4: false },
        });
        assert!(args.contains("-c:v copy"), "{args}");
        assert!(!args.contains("nvenc"), "{args}");
    }

    #[test]
    fn raw_camera_input_names_its_format_and_size() {
        let args = joined(&Spec {
            video: VideoIn { fmt: PixFmt::Yuyv, width: 720, height: 576, fps: (25, 1) },
            audio: None,
            encoder: Encoder::X264,
            output: Output::Record { path: "a.mkv".into(), copy: false, to_mp4: false },
        });
        assert!(
            args.contains("-f rawvideo -pixel_format yuyv422 -video_size 720x576 -framerate 25/1 -i pipe:0"),
            "{args}"
        );
        assert!(args.contains("-g 50"), "{args}");
    }

    #[test]
    fn stream_without_audio_device_gets_silence() {
        let args = joined(&Spec {
            video: video(PixFmt::Mjpeg),
            audio: None,
            encoder: Encoder::X264,
            output: Output::Stream { url: "rtmps://host/app/key".into(), shape: StreamShape::new(4500) },
        });
        assert!(args.contains("anullsrc"), "{args}");
        assert!(args.contains("-map 0:v:0 -map 1:a:0"), "{args}");
        assert!(args.contains("-b:v 4500k -maxrate 4500k -bufsize 4500k"), "{args}");
        assert!(args.contains("-c:a aac"), "{args}");
        assert!(args.ends_with("-f flv -flvflags no_duration_filesize rtmps://host/app/key"), "{args}");
    }

    /// The lab's findings for a swinging satellite uplink: 720p, short
    /// queues, a stalled connection given up after 5 s.
    #[test]
    fn streams_are_lean() {
        let args = joined(&Spec {
            video: VideoIn { fmt: PixFmt::Nv12, width: 1920, height: 1080, fps: (30, 1) },
            audio: None,
            encoder: Encoder::X264,
            output: Output::Stream { url: "rtmps://host/app/key".into(), shape: StreamShape::new(2000) },
        });
        assert!(args.contains("-thread_queue_size 4 "), "{args}");
        assert!(args.contains("-vf scale=-2:720"), "{args}");
        assert!(args.contains("-b:v 2000k -maxrate 2000k -bufsize 2000k"), "{args}");
        assert!(args.contains("-send_buffer_size 131072 -rw_timeout 5000000"), "{args}");
        assert_eq!(stream_rate((60, 1), 30.0), (60, 2));
        assert_eq!(stream_rate((25, 1), 30.0), (25, 1));
        assert_eq!(stream_rate((50, 1), 30.0), (50, 2));
    }

    #[test]
    fn streams_are_baseline_without_b_frames_on_every_encoder() {
        for encoder in [Encoder::X264, Encoder::Nvenc, Encoder::Qsv, Encoder::Amf, Encoder::MediaCodec] {
            let args = joined(&Spec {
                video: video(PixFmt::Yuyv),
                audio: None,
                encoder,
                output: Output::Stream { url: "rtmp://host/app/key".into(), shape: StreamShape::new(2500) },
            });
            assert!(
                args.contains("-profile:v baseline") || args.contains("-profile:v constrained_baseline"),
                "{args}"
            );
            if encoder != Encoder::X264 {
                // x264's baseline has none anyway; the others decide themselves.
                assert!(args.contains("-bf 0"), "{args}");
            }
            assert!(args.contains("-g 60"), "{args}");
        }
        // Recordings keep the better profiles.
        let args = joined(&Spec {
            video: video(PixFmt::Yuyv),
            audio: None,
            encoder: Encoder::Nvenc,
            output: Output::Record { path: "a.mkv".into(), copy: false, to_mp4: true },
        });
        assert!(!args.contains("-profile:v"), "{args}");
    }

    #[test]
    fn registry_paths_are_expanded() {
        // SAFETY: a variable no other test reads.
        unsafe { std::env::set_var("SHOWME_TEST_EXPAND", "C:\\Users\\Тест") };
        assert_eq!(
            expand_env("%SHOWME_TEST_EXPAND%\\AppData\\Local\\Microsoft\\WinGet\\Links;C:\\ffmpeg\\bin"),
            "C:\\Users\\Тест\\AppData\\Local\\Microsoft\\WinGet\\Links;C:\\ffmpeg\\bin"
        );
        assert_eq!(expand_env("%SHOWME_NOT_SET_ANYWHERE%\\x"), "%SHOWME_NOT_SET_ANYWHERE%\\x");
        assert_eq!(expand_env("100% sure %%"), "100% sure %%");
    }

    #[test]
    fn ffmpeg_is_found_inside_an_unpacked_archive() {
        let dir = std::env::temp_dir().join(format!("show-me-find-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // winget's layout: Packages/Gyan.FFmpeg_<source>/ffmpeg-<version>-full_build/bin/
        let package = dir.join("Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe");
        for version in ["ffmpeg-7.1-full_build", "ffmpeg-8.0-full_build"] {
            std::fs::create_dir_all(package.join(version).join("bin")).unwrap();
            std::fs::write(package.join(version).join("bin").join("ffmpeg.exe"), b"").unwrap();
        }
        std::fs::create_dir_all(dir.join("SomethingElse").join("bin")).unwrap();
        std::fs::write(dir.join("SomethingElse").join("bin").join("ffmpeg.exe"), b"").unwrap();

        let found: Vec<PathBuf> = unpacked(&dir, "ffmpeg.exe").into_iter().filter(|p| p.is_file()).collect();
        assert_eq!(
            found,
            vec![
                package.join("ffmpeg-8.0-full_build").join("bin").join("ffmpeg.exe"),
                package.join("ffmpeg-7.1-full_build").join("bin").join("ffmpeg.exe")
            ]
        );
        assert!(unpacked(&dir.join("missing"), "ffmpeg.exe").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stream_key_stays_out_of_the_log() {
        let shown = redact(&["-f".into(), "flv".into(), "rtmps://a.example/live2/secret-key".into()]);
        assert_eq!(shown[2], "rtmps://a.example/live2/<key>");
    }

    #[test]
    fn pacer_writes_each_on_time_frame_once() {
        let mut pacer = Pacer::new(30.0);
        let start = Instant::now();
        let total: u32 = (0..300)
            .map(|i| {
                // Up to 8 ms of jitter either way around a 33.3 ms period.
                let jitter = ((i * 7) % 17) as f64 - 8.0;
                pacer.copies(start + Duration::from_secs_f64((i as f64 / 30.0) + jitter / 1000.0 + 0.008))
            })
            .inspect(|&n| assert_eq!(n, 1))
            .sum();
        assert_eq!(total, 300);
    }

    #[test]
    fn pacer_repeats_and_skips_to_follow_the_clock() {
        // A 25 fps camera recorded as 30 fps: ten seconds must give 300 frames.
        let mut pacer = Pacer::new(30.0);
        let start = Instant::now();
        let total: u32 =
            (0..250).map(|i| pacer.copies(start + Duration::from_secs_f64(i as f64 / 25.0))).sum();
        assert!((299..=301).contains(&total), "{total}");

        // A 60 fps camera recorded as 30 fps: every second frame is left out.
        let mut pacer = Pacer::new(30.0);
        let total: u32 =
            (0..600).map(|i| pacer.copies(start + Duration::from_secs_f64(i as f64 / 60.0))).sum();
        assert!((299..=301).contains(&total), "{total}");
    }

    #[test]
    fn pacer_does_not_fill_a_long_stall() {
        let mut pacer = Pacer::new(30.0);
        let start = Instant::now();
        assert_eq!(pacer.copies(start), 1);
        assert_eq!(pacer.copies(start + Duration::from_secs(5)), 1);
        assert_eq!(pacer.copies(start + Duration::from_secs_f64(5.0 + 1.0 / 30.0)), 1);
    }

    #[test]
    fn pulse_sources_are_parsed_without_monitors() {
        let text = "Auto-detected sources for pulse:\n\
            \x20 alsa_output.pci-0000_00_1f.3.analog-stereo.monitor [Monitor of Built-in Audio]\n\
            * alsa_input.usb-MACROSILICON_USB_Video-02.analog-stereo [USB Video Analog Stereo]\n";
        assert_eq!(
            parse_pulse_sources(text),
            vec![AudioDevice {
                id: "alsa_input.usb-MACROSILICON_USB_Video-02.analog-stereo".into(),
                label: "USB Video Analog Stereo".into(),
            }]
        );
    }

    #[test]
    fn dshow_audio_devices_are_parsed() {
        let text = "[dshow @ 000001] \"USB Video\" (video)\n\
            [dshow @ 000001]   Alternative name \"@device_pnp_x\"\n\
            [dshow @ 000001] \"Digital Audio Interface (USB Digital Audio)\" (audio)\n";
        let found = parse_dshow_audio(text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "Digital Audio Interface (USB Digital Audio)");
    }
}
