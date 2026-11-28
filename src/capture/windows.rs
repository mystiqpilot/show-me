//! Media Foundation capture through the `nokhwa` crate.

use anyhow::{Context, anyhow};
use nokhwa::Camera;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
};

use super::{DeviceInfo, Mode, PixFmt, ReadError, choose_mode, sort_modes};

const FORMATS: &[FrameFormat] = &[FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12];

fn pixfmt(f: FrameFormat) -> Option<PixFmt> {
    match f {
        FrameFormat::MJPEG => Some(PixFmt::Mjpeg),
        FrameFormat::YUYV => Some(PixFmt::Yuyv),
        FrameFormat::NV12 => Some(PixFmt::Nv12),
        _ => None,
    }
}

fn frame_format(f: PixFmt) -> Option<FrameFormat> {
    match f {
        PixFmt::Mjpeg => Some(FrameFormat::MJPEG),
        PixFmt::Yuyv => Some(FrameFormat::YUYV),
        PixFmt::Nv12 => Some(FrameFormat::NV12),
        PixFmt::Uyvy => None,
    }
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let Ok(found) = nokhwa::query(ApiBackend::MediaFoundation) else {
        return Vec::new();
    };
    found
        .into_iter()
        .map(|info| DeviceInfo {
            id: match info.index() {
                CameraIndex::Index(n) => n.to_string(),
                CameraIndex::String(s) => s.clone(),
            },
            name: info.human_name(),
        })
        .collect()
}

pub struct Stream {
    cam: Camera,
}

impl Stream {
    pub fn open(id: &str, wanted_mode: &str) -> anyhow::Result<(Self, Vec<Mode>, Mode)> {
        let index = match id.parse::<u32>() {
            Ok(n) => CameraIndex::Index(n),
            Err(_) => CameraIndex::String(id.to_owned()),
        };
        let request = RequestedFormat::with_formats(RequestedFormatType::None, FORMATS);
        let mut cam = Camera::with_backend(index, request, ApiBackend::MediaFoundation)
            .map_err(|e| anyhow!("cannot open the camera: {e}"))?;

        let mut modes: Vec<Mode> = cam
            .compatible_camera_formats()
            .map_err(|e| anyhow!("cannot list the camera formats: {e}"))?
            .into_iter()
            .filter_map(|f| {
                Some(Mode {
                    fmt: pixfmt(f.format())?,
                    width: f.resolution().width(),
                    height: f.resolution().height(),
                    fps_num: f.frame_rate(),
                    fps_den: 1,
                })
            })
            .filter(|m| m.fps_num > 0)
            .collect();
        sort_modes(&mut modes);

        let mode = choose_mode(&modes, wanted_mode)
            .ok_or_else(|| anyhow!("no MJPEG, YUY2 or NV12 format on this device"))?;
        let format = frame_format(mode.fmt).context("unsupported format")?;
        // The exact mode is known, so set it directly: the suggested
        // replacement would list and match all formats a second time.
        #[allow(deprecated)]
        cam.set_camera_format(CameraFormat::new(
            Resolution::new(mode.width, mode.height),
            format,
            mode.fps_num,
        ))
        .map_err(|e| anyhow!("cannot set the video format: {e}"))?;
        cam.open_stream().map_err(|e| anyhow!("cannot start the video stream: {e}"))?;
        Ok((Stream { cam }, modes, mode))
    }

    pub fn read(&mut self) -> Result<Vec<u8>, ReadError> {
        match self.cam.frame_raw() {
            Ok(data) => Ok(data.into_owned()),
            Err(e) => Err(ReadError::Lost(e.to_string())),
        }
    }
}
