//! Settings kept between runs, as a small TOML file the user may also edit.

use std::path::PathBuf;

use crate::i18n::tr;
use serde::{Deserialize, Serialize};

pub use crate::look::Look;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Aspect {
    #[default]
    Auto,
    #[serde(rename = "4:3")]
    FourThree,
    #[serde(rename = "16:9")]
    SixteenNine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoRecord {
    /// Record only when the user says so.
    #[default]
    Off,
    /// Record while the video device is connected.
    Connect,
    /// One file per flight: record while there is a live picture.
    Signal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// H.264: small files that play and upload everywhere.
    #[default]
    H264,
    /// The camera's own MJPEG stream, untouched: large files, no CPU load.
    Original,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
}

/// Corner of the picture the on-screen badge sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => tr("Top left"),
            Corner::TopRight => tr("Top right"),
            Corner::BottomLeft => tr("Bottom left"),
            Corner::BottomRight => tr("Bottom right"),
        }
    }
}

/// What the clock in the OSD shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Clock {
    #[default]
    Off,
    Time,
    DateTime,
}

impl Clock {
    pub const ALL: [Clock; 3] = [Clock::Off, Clock::Time, Clock::DateTime];

    pub fn label(self) -> &'static str {
        match self {
            Clock::Off => tr("Off"),
            Clock::Time => tr("Time"),
            Clock::DateTime => tr("Date and time"),
        }
    }

    /// `chrono` format of the clock's text.
    pub fn format(self) -> Option<&'static str> {
        match self {
            Clock::Off => None,
            Clock::Time => Some("%H:%M:%S"),
            Clock::DateTime => Some("%Y-%m-%d %H:%M:%S"),
        }
    }
}

/// The OSD: a callsign badge in a corner and, if wanted, a clock in the same
/// style. The window shows it (`show`), the stream carries it burnt in
/// (`in_stream`), recordings get it as a subtitle file next to them and, if
/// asked, burnt in. `opacity`, `radius`, `border` and the colours mean the
/// same as in the callsign badge template: pixels refer to its 228 px tall
/// badge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    pub show: bool,
    pub text: String,
    pub position: Corner,
    /// Height of the badge in percent of the picture height.
    pub size: f32,
    /// Background opacity in percent.
    pub opacity: f32,
    /// Corner rounding in template pixels.
    pub radius: f32,
    /// Border width in template pixels.
    pub border: f32,
    pub text_color: String,
    pub bg_color: String,
    pub border_color: String,
    pub clock: Clock,
    pub clock_position: Corner,
    /// Burn the OSD into the stream.
    pub in_stream: bool,
    /// Burn the OSD into recordings too; they are then always re-encoded.
    pub in_recordings: bool,
    /// Write the OSD as a subtitle file next to each recording.
    pub subtitles: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay {
            show: true,
            text: String::new(),
            position: Corner::TopLeft,
            size: 8.0,
            opacity: 68.3,
            radius: 36.0,
            border: 10.5,
            text_color: "#ffff00".into(),
            bg_color: "#000000".into(),
            border_color: "#ff0000".into(),
            clock: Clock::Off,
            clock_position: Corner::TopRight,
            in_stream: true,
            in_recordings: false,
            subtitles: true,
        }
    }
}

impl Overlay {
    /// Back to the template's look; text, corner and size stay.
    pub fn reset_look(&mut self) {
        let template = Overlay::default();
        self.opacity = template.opacity;
        self.radius = template.radius;
        self.border = template.border;
        self.text_color = template.text_color;
        self.bg_color = template.bg_color;
        self.border_color = template.border_color;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Name of the video device to use; empty picks the first external one.
    pub device: String,
    /// Capture mode such as `1280x720@60 MJPEG`; empty picks automatically.
    pub mode: String,
    pub aspect: Aspect,
    pub auto_record: AutoRecord,
    /// Start a new file every so many minutes; 0 never splits by time.
    pub split_minutes: u32,
    pub quality: Quality,
    pub container: Container,
    /// Audio input to record and stream; empty records no sound.
    pub audio: String,
    /// Where recordings go; empty means `Videos/FPV`.
    pub record_dir: String,
    pub stream_url: String,
    pub stream_key: String,
    pub stream_kbps: u32,
    pub show_stats: bool,
    /// Desktop window without the system's frame: dragged by the picture,
    /// resized at its edges.
    pub frameless: bool,
    /// Desktop window kept above other windows (not on Wayland).
    pub always_on_top: bool,
    /// `auto` follows the system (Ukrainian for Ukrainian and Russian), or `uk`, `en`.
    pub language: String,
    /// Seconds without a picture before a by-signal recording is closed.
    pub signal_grace_s: f32,
    /// `auto`, `x264`, `nvenc`, `qsv` or `amf`.
    pub encoder: String,
    /// The ffmpeg program (or its folder); empty looks in the usual places.
    pub ffmpeg: String,
    /// Wait for the display refresh. Off shows each frame at once.
    pub vsync: bool,
    pub overlay: Overlay,
    /// Brightness, contrast and thermal palette for the screen and the stream.
    pub look: Look,
    /// A custom effect after those: a file in the shaders folder; empty for none.
    pub shader: String,
    /// Wheel zoom: how it follows the pointer, and whether the stream and
    /// recordings show it.
    pub zoom: crate::zoom::Settings,
    /// The user's own images over the picture and where they show.
    pub images: crate::images::Images,
    /// Anti-haze for the screen and the stream.
    pub haze: crate::haze::Settings,
    /// Focus assist: peaking on the picture, a sharpness meter in the window.
    pub focus: crate::focus::Settings,
    /// Motion for a still camera: highlight what moves, or magnify it.
    pub motion: crate::motion::Settings,
    /// Object detection with an ONNX model.
    pub detect: crate::detect::Settings,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            device: String::new(),
            mode: String::new(),
            aspect: Aspect::Auto,
            auto_record: AutoRecord::Off,
            split_minutes: 0,
            quality: Quality::H264,
            container: Container::Mp4,
            audio: String::new(),
            record_dir: String::new(),
            stream_url: String::new(),
            stream_key: String::new(),
            stream_kbps: 1500,
            show_stats: false,
            frameless: false,
            always_on_top: false,
            language: "auto".into(),
            signal_grace_s: 5.0,
            encoder: "auto".into(),
            ffmpeg: String::new(),
            vsync: false,
            overlay: Overlay::default(),
            look: Look::default(),
            shader: String::new(),
            zoom: crate::zoom::Settings::default(),
            images: crate::images::Images::default(),
            haze: crate::haze::Settings::default(),
            focus: crate::focus::Settings::default(),
            motion: crate::motion::Settings::default(),
            detect: crate::detect::Settings::default(),
        }
    }
}

impl Config {
    /// `SHOWME_CONFIG` names another file, for tests and portable setups.
    pub fn path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("SHOWME_CONFIG").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
        Some(dirs::config_dir()?.join("show-me").join("config.toml"))
    }

    pub fn load() -> Config {
        let Some(path) = Self::path() else { return Config::default() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Config::default() };
        match toml::from_str(&text) {
            Ok(config) => config,
            Err(e) => {
                log::warn!("ignoring {}: {e}", path.display());
                Config::default()
            }
        }
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        let text = match toml::to_string_pretty(self) {
            Ok(text) => text,
            Err(e) => {
                log::warn!("cannot write settings: {e}");
                return;
            }
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Write beside the file and rename, so a crash never leaves half a file.
        let tmp = path.with_extension("toml.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)) {
            log::warn!("cannot save {}: {e}", path.display());
        }
    }

    pub fn record_dir(&self) -> PathBuf {
        if !self.record_dir.is_empty() {
            return PathBuf::from(&self.record_dir);
        }
        // `SHOWME_RECORD_DIR` is how Android names its shared video folder.
        if let Some(dir) = std::env::var_os("SHOWME_RECORD_DIR").filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
        dirs::video_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from(".")).join("FPV")
    }

    pub fn grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f32(self.signal_grace_s.clamp(0.5, 600.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let config = Config {
            device: "USB Video".into(),
            aspect: Aspect::SixteenNine,
            auto_record: AutoRecord::Signal,
            quality: Quality::Original,
            split_minutes: 5,
            ..Config::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("aspect = \"16:9\""), "{text}");
        assert!(text.contains("auto_record = \"signal\""), "{text}");
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn overlay_is_a_table_of_its_own_and_survives_a_round_trip() {
        let mut config = Config::default();
        config.overlay.text = "Тест 07".into();
        config.overlay.position = Corner::BottomRight;
        config.overlay.border = 4.5;
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("[overlay]"), "{text}");
        assert!(text.contains("position = \"bottom-right\""), "{text}");
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);

        // A file from before the overlay existed gets the template's look.
        let old: Config = toml::from_str("split_minutes = 3\n").unwrap();
        assert_eq!(old.overlay, Overlay::default());
        // A partly written table keeps the other defaults.
        let partial: Config = toml::from_str("[overlay]\ntext = \"A\"\n").unwrap();
        assert_eq!(partial.overlay.border_color, "#ff0000");

        let mut changed = config.overlay.clone();
        changed.reset_look();
        assert_eq!((changed.border, changed.text.as_str()), (10.5, "Тест 07"));
        assert_eq!(changed.position, Corner::BottomRight);
    }

    #[test]
    fn missing_and_unknown_keys_fall_back_to_defaults() {
        let config: Config = toml::from_str("split_minutes = 3\nfuture_key = 1\n").unwrap();
        assert_eq!(config.split_minutes, 3);
        assert_eq!(config.stream_kbps, 1500);
    }
}
