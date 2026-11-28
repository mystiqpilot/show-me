//! Video capture: one small API over V4L2 (Linux), Media Foundation (Windows),
//! USB host with libuvc (Android) and a built-in test source.

use std::time::Instant;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(target_os = "android")]
#[path = "android.rs"]
mod platform;

pub mod testsrc;

/// Pixel formats the app can show and record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixFmt {
    Mjpeg,
    Yuyv,
    /// Not offered by the Windows backend.
    #[cfg_attr(windows, allow(dead_code))]
    Uyvy,
    Nv12,
}

impl PixFmt {
    pub fn label(self) -> &'static str {
        match self {
            PixFmt::Mjpeg => "MJPEG",
            PixFmt::Yuyv => "YUYV",
            PixFmt::Uyvy => "UYVY",
            PixFmt::Nv12 => "NV12",
        }
    }

    /// Name of the format for ffmpeg's rawvideo demuxer; `None` for MJPEG.
    pub fn ffmpeg_pix_fmt(self) -> Option<&'static str> {
        match self {
            PixFmt::Mjpeg => None,
            PixFmt::Yuyv => Some("yuyv422"),
            PixFmt::Uyvy => Some("uyvy422"),
            PixFmt::Nv12 => Some("nv12"),
        }
    }

    /// Exact size of one uncompressed frame; `None` for MJPEG.
    pub fn frame_bytes(self, width: u32, height: u32) -> Option<usize> {
        let px = width as usize * height as usize;
        match self {
            PixFmt::Mjpeg => None,
            PixFmt::Yuyv | PixFmt::Uyvy => Some(px * 2),
            PixFmt::Nv12 => Some(px * 3 / 2),
        }
    }
}

/// One capture mode a device offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub fmt: PixFmt,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
}

impl Mode {
    pub fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }

    fn fps_text(&self) -> String {
        let f = self.fps();
        if (f - f.round()).abs() < 0.005 { format!("{}", f.round() as u32) } else { format!("{f:.2}") }
    }

    /// Text for the menu, for example `1280×720  60 fps  MJPEG`.
    pub fn label(&self) -> String {
        format!("{}×{}  {} fps  {}", self.width, self.height, self.fps_text(), self.fmt.label())
    }

    /// Stable text for the config file, for example `1280x720@60 MJPEG`.
    pub fn key(&self) -> String {
        format!("{}x{}@{} {}", self.width, self.height, self.fps_text(), self.fmt.label())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// What the backend opens: a device path on Linux, an index on Windows.
    pub id: String,
    /// Name shown to the user and stored in the config.
    pub name: String,
}

/// One frame exactly as the device delivered it.
pub struct RawFrame {
    pub fmt: PixFmt,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    /// When the frame left the driver.
    pub ts: Instant,
    /// Counts device opens, so consumers can tell a new stream from the old one.
    pub generation: u64,
}

pub enum ReadError {
    /// No frame within the poll interval; the device may still be fine.
    #[cfg_attr(windows, allow(dead_code))]
    Timeout,
    /// The device is gone or broken.
    Lost(String),
}

/// The mode used when the user has not chosen one: the largest picture among
/// modes of at least 24 fps, then the highest rate, then uncompressed before
/// MJPEG (no decode, no compression delay in the device).
pub fn pick_auto(modes: &[Mode]) -> Option<Mode> {
    let rank = |m: &Mode| {
        (m.fps() >= 23.9, m.width as u64 * m.height as u64, (m.fps() * 100.0) as u64, m.fmt != PixFmt::Mjpeg)
    };
    modes.iter().copied().max_by_key(rank)
}

/// The mode stored in the config if the device still offers it, else the automatic one.
pub fn choose_mode(modes: &[Mode], wanted_key: &str) -> Option<Mode> {
    if !wanted_key.is_empty()
        && let Some(m) = modes.iter().find(|m| m.key() == wanted_key)
    {
        return Some(*m);
    }
    pick_auto(modes)
}

pub fn sort_modes(modes: &mut Vec<Mode>) {
    modes.sort_by(|a, b| {
        (b.width as u64 * b.height as u64, b.width)
            .cmp(&(a.width as u64 * a.height as u64, a.width))
            .then(b.fps().total_cmp(&a.fps()))
            .then((a.fmt as u8).cmp(&(b.fmt as u8)))
    });
    modes.dedup();
}

pub fn list_devices() -> Vec<DeviceInfo> {
    if testsrc::enabled() {
        return testsrc::list_devices();
    }
    platform::list_devices()
}

pub enum Stream {
    Real(platform::Stream),
    Test(testsrc::Stream),
}

impl Stream {
    /// Opens the device and starts streaming. Returns every supported mode
    /// and the one in use.
    pub fn open(id: &str, wanted_mode: &str) -> anyhow::Result<(Stream, Vec<Mode>, Mode)> {
        if testsrc::enabled() {
            let (s, modes, mode) = testsrc::Stream::open()?;
            return Ok((Stream::Test(s), modes, mode));
        }
        let (s, modes, mode) = platform::Stream::open(id, wanted_mode)?;
        Ok((Stream::Real(s), modes, mode))
    }

    /// Blocks until the next frame, a timeout or the loss of the device.
    pub fn read(&mut self) -> Result<Vec<u8>, ReadError> {
        match self {
            Stream::Real(s) => s.read(),
            Stream::Test(s) => s.read(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(fmt: PixFmt, w: u32, h: u32, fps: u32) -> Mode {
        Mode { fmt, width: w, height: h, fps_num: fps, fps_den: 1 }
    }

    #[test]
    fn auto_prefers_resolution_then_rate_then_raw() {
        // MS2109-class HDMI dongle: 1080p raw only at 5 fps.
        let modes = [
            m(PixFmt::Yuyv, 1920, 1080, 5),
            m(PixFmt::Mjpeg, 1920, 1080, 30),
            m(PixFmt::Mjpeg, 1280, 720, 60),
            m(PixFmt::Yuyv, 640, 480, 30),
        ];
        assert_eq!(pick_auto(&modes), Some(m(PixFmt::Mjpeg, 1920, 1080, 30)));

        // Same size and rate in both formats: uncompressed wins.
        let modes = [m(PixFmt::Mjpeg, 640, 480, 30), m(PixFmt::Yuyv, 640, 480, 30)];
        assert_eq!(pick_auto(&modes), Some(m(PixFmt::Yuyv, 640, 480, 30)));

        // PAL analog bridge: only 25 fps exists.
        let modes = [m(PixFmt::Yuyv, 720, 576, 25)];
        assert_eq!(pick_auto(&modes), Some(m(PixFmt::Yuyv, 720, 576, 25)));
    }

    #[test]
    fn stored_mode_wins_when_still_offered() {
        let modes = [m(PixFmt::Mjpeg, 1920, 1080, 30), m(PixFmt::Mjpeg, 1280, 720, 60)];
        assert_eq!(choose_mode(&modes, "1280x720@60 MJPEG"), Some(m(PixFmt::Mjpeg, 1280, 720, 60)));
        assert_eq!(choose_mode(&modes, "800x600@30 YUYV"), Some(m(PixFmt::Mjpeg, 1920, 1080, 30)));
    }

    #[test]
    fn ntsc_rate_is_printed_with_decimals() {
        let mode = Mode { fmt: PixFmt::Yuyv, width: 720, height: 480, fps_num: 30000, fps_den: 1001 };
        assert_eq!(mode.key(), "720x480@29.97 YUYV");
    }
}
