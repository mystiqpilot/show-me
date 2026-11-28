//! Android: the receiver is a USB device the phone hosts. Java finds it, asks
//! the user for permission and opens it; libusb and libuvc (C, built by
//! `build.rs`) then run the video stream on the opened file descriptor.
//!
//! Not yet run against a real device: see the project notes.

use std::ffi::{CStr, c_char, c_int};
use std::ptr;

use anyhow::{anyhow, bail};

use super::{DeviceInfo, Mode, PixFmt, ReadError, choose_mode, sort_modes};
use crate::platform::android as java;

// Links the libusb that the C layer below calls.
extern crate libusb1_sys;

const READ_TIMEOUT_MS: c_int = 500;

/// Mirrors `struct fpv_mode` in `uvc_shim.c`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawMode {
    format: u32,
    width: u32,
    height: u32,
    /// Frame interval in units of 100 ns.
    interval: u32,
}

#[repr(C)]
struct Handle {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn fpv_uvc_open(fd: c_int, out: *mut *mut Handle) -> c_int;
    fn fpv_uvc_mode_count(handle: *const Handle) -> c_int;
    fn fpv_uvc_get_mode(handle: *const Handle, index: c_int, out: *mut RawMode) -> c_int;
    fn fpv_uvc_start(handle: *mut Handle, index: c_int) -> c_int;
    fn fpv_uvc_read(handle: *mut Handle, data: *mut *const u8, len: *mut usize, timeout_ms: c_int) -> c_int;
    fn fpv_uvc_close(handle: *mut Handle);
    fn fpv_uvc_strerror(error: c_int) -> *const c_char;
}

fn error_text(code: c_int) -> String {
    // SAFETY: libuvc returns a pointer to a static string for any code.
    let text = unsafe { fpv_uvc_strerror(code) };
    if text.is_null() {
        return format!("error {code}");
    }
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn to_mode(raw: RawMode) -> Option<Mode> {
    let fmt = match raw.format {
        0 => PixFmt::Mjpeg,
        1 => PixFmt::Yuyv,
        2 => PixFmt::Uyvy,
        3 => PixFmt::Nv12,
        _ => return None,
    };
    if raw.interval == 0 || raw.width == 0 || raw.height == 0 {
        return None;
    }
    // Frames per second = 10 000 000 / interval; 400000 becomes 25/1.
    let divisor = gcd(10_000_000, raw.interval);
    Some(Mode {
        fmt,
        width: raw.width,
        height: raw.height,
        fps_num: 10_000_000 / divisor,
        fps_den: raw.interval / divisor,
    })
}

pub fn list_devices() -> Vec<DeviceInfo> {
    // One device per line: system name, tab, name to show.
    java::call_string0("usbVideoDevices")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            Some(DeviceInfo { id: id.to_owned(), name: name.to_owned() })
        })
        .collect()
}

pub struct Stream {
    handle: *mut Handle,
    id: String,
}

impl Stream {
    pub fn open(id: &str, wanted_mode: &str) -> anyhow::Result<(Self, Vec<Mode>, Mode)> {
        match java::call_int("openUsb", id) {
            Some(fd) if fd >= 0 => Self::open_fd(id, fd, wanted_mode).inspect_err(|_| {
                java::call_void("closeUsb", &[id]);
            }),
            // The system's question is on screen; the next try follows by itself.
            Some(-1) => bail!("allow the app to use this USB device"),
            _ => bail!("cannot open the USB device"),
        }
    }

    fn open_fd(id: &str, fd: c_int, wanted_mode: &str) -> anyhow::Result<(Self, Vec<Mode>, Mode)> {
        let mut handle = ptr::null_mut();
        // SAFETY: `fd` is an open USB device; on success `handle` is ours
        // until `fpv_uvc_close`.
        let code = unsafe { fpv_uvc_open(fd, &mut handle) };
        if code != 0 || handle.is_null() {
            bail!("USB video: {}", error_text(code));
        }
        // From here on, dropping the stream closes everything.
        let stream = Stream { handle, id: id.to_owned() };

        let count = unsafe { fpv_uvc_mode_count(handle) };
        let mut offered = Vec::new();
        for index in 0..count {
            let mut raw = RawMode::default();
            if unsafe { fpv_uvc_get_mode(handle, index, &mut raw) } == 0
                && let Some(mode) = to_mode(raw)
            {
                offered.push((mode, index));
            }
        }
        let mut modes: Vec<Mode> = offered.iter().map(|(mode, _)| *mode).collect();
        sort_modes(&mut modes);
        let mode = choose_mode(&modes, wanted_mode)
            .ok_or_else(|| anyhow!("no MJPEG, YUYV, UYVY or NV12 format on this device"))?;
        let index = offered.iter().find(|(m, _)| *m == mode).map(|(_, index)| *index).unwrap_or(0);

        let code = unsafe { fpv_uvc_start(handle, index) };
        if code != 0 {
            bail!("cannot start the video stream: {}", error_text(code));
        }
        Ok((stream, modes, mode))
    }

    pub fn read(&mut self) -> Result<Vec<u8>, ReadError> {
        let mut data = ptr::null();
        let mut len = 0usize;
        // SAFETY: on 0 the pointer is valid for `len` bytes until the next
        // call on this handle; it is copied before returning.
        match unsafe { fpv_uvc_read(self.handle, &mut data, &mut len, READ_TIMEOUT_MS) } {
            0 if !data.is_null() => Ok(unsafe { std::slice::from_raw_parts(data, len) }.to_vec()),
            0 | 1 => Err(ReadError::Timeout),
            code => Err(ReadError::Lost(error_text(code))),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // libuvc first (it still talks to the device), then Java's connection.
        unsafe { fpv_uvc_close(self.handle) };
        java::call_void("closeUsb", &[&self.id]);
    }
}
