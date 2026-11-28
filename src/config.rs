//! Settings kept between runs, as a small TOML file the user may also edit.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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
    /// Seconds without a picture before a by-signal recording is closed.
    pub signal_grace_s: f32,
    /// `auto`, `x264`, `nvenc`, `qsv` or `amf`.
    pub encoder: String,
    /// Wait for the display refresh. Off shows each frame at once.
    pub vsync: bool,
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
            stream_kbps: 4500,
            show_stats: false,
            signal_grace_s: 5.0,
            encoder: "auto".into(),
            vsync: false,
        }
    }
}

impl Config {
    /// `FPV_CONFIG` names another file, for tests and portable setups.
    pub fn path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("FPV_CONFIG").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
        Some(dirs::config_dir()?.join("fpv-recorder").join("config.toml"))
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
    fn missing_and_unknown_keys_fall_back_to_defaults() {
        let config: Config = toml::from_str("split_minutes = 3\nfuture_key = 1\n").unwrap();
        assert_eq!(config.split_minutes, 3);
        assert_eq!(config.stream_kbps, 4500);
    }
}
