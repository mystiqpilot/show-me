//! V4L2 capture through memory-mapped buffers.

use std::io::ErrorKind;
use std::time::Duration;

use anyhow::{Context, anyhow};
use v4l::buffer::Type;
use v4l::capability::Flags as CapFlags;
use v4l::frameinterval::FrameIntervalEnum;
use v4l::framesize::FrameSizeEnum;
use v4l::io::mmap::Stream as MmapStream;
use v4l::io::traits::CaptureStream;
use v4l::io::traits::Stream as _;
use v4l::video::Capture;
use v4l::video::capture::Parameters;
use v4l::{Device, FourCC, Fraction};

use super::{DeviceInfo, Mode, PixFmt, ReadError, choose_mode, sort_modes};

/// Few buffers keep the driver queue short: a frame the app has not taken yet
/// is at most this many frames old.
const BUFFERS: u32 = 3;
const POLL_TIMEOUT: Duration = Duration::from_millis(500);

fn pixfmt(fourcc: FourCC) -> Option<PixFmt> {
    match &fourcc.repr {
        b"MJPG" | b"JPEG" => Some(PixFmt::Mjpeg),
        b"YUYV" => Some(PixFmt::Yuyv),
        b"UYVY" => Some(PixFmt::Uyvy),
        b"NV12" => Some(PixFmt::Nv12),
        _ => None,
    }
}

fn fourcc(fmt: PixFmt) -> FourCC {
    FourCC::new(match fmt {
        PixFmt::Mjpeg => b"MJPG",
        PixFmt::Yuyv => b"YUYV",
        PixFmt::Uyvy => b"UYVY",
        PixFmt::Nv12 => b"NV12",
    })
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let mut nodes = v4l::context::enum_devices();
    nodes.sort_by_key(|n| n.index());
    let mut out = Vec::new();
    for node in nodes {
        let Ok(dev) = Device::with_path(node.path()) else { continue };
        let Ok(caps) = dev.query_caps() else { continue };
        // A UVC camera also has a metadata node; only the capture node counts.
        if !caps.capabilities.contains(CapFlags::VIDEO_CAPTURE) {
            continue;
        }
        if dev.enum_formats().map(|f| f.is_empty()).unwrap_or(true) {
            continue;
        }
        out.push(DeviceInfo { id: node.path().to_string_lossy().into_owned(), name: caps.card });
    }
    out
}

fn modes(dev: &Device) -> Vec<Mode> {
    let mut out = Vec::new();
    for desc in dev.enum_formats().unwrap_or_default() {
        let Some(fmt) = pixfmt(desc.fourcc) else { continue };

        let mut sizes = Vec::new();
        for size in dev.enum_framesizes(desc.fourcc).unwrap_or_default() {
            if let FrameSizeEnum::Discrete(d) = size.size {
                sizes.push((d.width, d.height));
            }
        }
        if sizes.is_empty() {
            // Stepwise sizes (loopback and some bridges): keep what is set now.
            if let Ok(f) = dev.format() {
                sizes.push((f.width, f.height));
            }
        }

        for (width, height) in sizes {
            let mut rates = Vec::new();
            for iv in dev.enum_frameintervals(desc.fourcc, width, height).unwrap_or_default() {
                if let FrameIntervalEnum::Discrete(f) = iv.interval
                    && f.numerator > 0
                    && f.denominator > 0
                {
                    // The interval is seconds per frame; the rate is its inverse.
                    rates.push((f.denominator, f.numerator));
                }
            }
            if rates.is_empty() {
                let current = dev
                    .params()
                    .ok()
                    .map(|p| (p.interval.denominator, p.interval.numerator))
                    .filter(|(n, d)| *n > 0 && *d > 0);
                rates.push(current.unwrap_or((30, 1)));
            }
            for (fps_num, fps_den) in rates {
                out.push(Mode { fmt, width, height, fps_num, fps_den });
            }
        }
    }
    sort_modes(&mut out);
    out
}

pub struct Stream {
    /// Taken out in `drop`, which may have to leave it unfreed.
    stream: Option<MmapStream<'static>>,
    _dev: Device,
}

impl Drop for Stream {
    /// The v4l crate panics while freeing a stream it cannot stop for any
    /// reason but a vanished device (ENODEV), and a second panic while
    /// unwinding would abort the app. So stop it here first: a stopped stream
    /// is freed without faults, and one that cannot even be stopped is left
    /// unfreed (a few buffers of a device that is gone or broken).
    fn drop(&mut self) {
        let Some(mut stream) = self.stream.take() else { return };
        match stream.stop() {
            Err(e) if e.raw_os_error() != Some(ENODEV) => {
                log::warn!("the video stream cannot be stopped ({e}); leaving it");
                std::mem::forget(stream);
            }
            _ => {
                let freed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(stream)));
                if freed.is_err() {
                    log::warn!("freeing the video stream failed");
                }
            }
        }
    }
}

/// Linux's ENODEV: the device node has gone.
const ENODEV: i32 = 19;

impl Stream {
    pub fn open(id: &str, wanted_mode: &str) -> anyhow::Result<(Self, Vec<Mode>, Mode)> {
        let dev = Device::with_path(id).with_context(|| format!("cannot open {id}"))?;
        let modes = modes(&dev);
        let mut mode = choose_mode(&modes, wanted_mode)
            .ok_or_else(|| anyhow!("no MJPEG, YUYV, UYVY or NV12 format on this device"))?;

        let mut format = dev.format().context("cannot read the current format")?;
        format.width = mode.width;
        format.height = mode.height;
        format.fourcc = fourcc(mode.fmt);
        let got = dev.set_format(&format).context("cannot set the video format")?;
        mode.fmt = pixfmt(got.fourcc)
            .ok_or_else(|| anyhow!("the device switched to an unsupported format {}", got.fourcc))?;
        mode.width = got.width;
        mode.height = got.height;

        // Not every driver lets the rate be set; what it reports back is what counts.
        let _ = dev.set_params(&Parameters::new(Fraction::new(mode.fps_den, mode.fps_num)));
        if let Ok(p) = dev.params()
            && p.interval.numerator > 0
            && p.interval.denominator > 0
        {
            mode.fps_num = p.interval.denominator;
            mode.fps_den = p.interval.numerator;
        }

        let mut stream = MmapStream::with_buffers(&dev, Type::VideoCapture, BUFFERS)
            .context("cannot start the video stream (is another program using the device?)")?;
        stream.set_timeout(POLL_TIMEOUT);
        Ok((Stream { stream: Some(stream), _dev: dev }, modes, mode))
    }

    pub fn read(&mut self) -> Result<Vec<u8>, ReadError> {
        let Some(stream) = self.stream.as_mut() else { return Err(ReadError::Lost("closed".into())) };
        match stream.next() {
            Ok((buf, meta)) => {
                let used = meta.bytesused as usize;
                let len = if used == 0 || used > buf.len() { buf.len() } else { used };
                Ok(buf[..len].to_vec())
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => Err(ReadError::Timeout),
            Err(e) => Err(ReadError::Lost(e.to_string())),
        }
    }
}
