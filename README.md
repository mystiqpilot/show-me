# FPV Recorder

A bare window that shows a UVC video source (analog 5.8 GHz USB receiver, HDMI capture dongle
on digital goggles, any webcam-class device) with as little delay as possible, and records it:
one file per flight if you want. Windows and Linux. No panels: everything is in the right-click
menu.

## Use

| Action | How |
|---|---|
| Menu | right-click |
| Full screen | `F11`, `F` or double-click; `Esc` leaves |
| Record / stop | `R` |
| Split: close this file, start the next without losing a frame | `S` |
| Statistics overlay (format, real frame rate, delay, signal measures) | `I` |

**Auto record** (menu):

- *While the device is connected*: recording starts when the receiver is plugged in or the app
  starts, and ends when it is unplugged.
- *One file per flight (by signal)*: recording starts when a live picture appears and the file
  is closed once there has been no picture for 5 seconds (blank screen, frozen no-signal slide,
  analog snow). The next flight becomes the next file.

**Split every** N minutes cuts a long recording into files of that length.

Recordings go to `Videos/FPV` (changeable in the menu) as `FPV_<date>_<time>.mp4`.
*Quality*: *Compact* is H.264; *Original* keeps the camera's own MJPEG stream untouched in an
`.mkv` (large, but no CPU load).

A recording is written as Matroska and turned into MP4 when it is closed, so a crash, a dead
battery or a pulled cable never costs more than the last second: what is left is a playable
`.mkv`.

**Streaming** (RTMP/RTMPS): *Stream settings…* takes the server URL
(for example `rtmps://a.rtmps.youtube.com/live2`) and the stream key once, then
*Start streaming* / *Stop streaming*. A lost connection is retried every 5 seconds.

## ffmpeg

Recording and streaming are done by `ffmpeg`, which the app starts in the background. The
picture itself does not need it.

- Linux: install `ffmpeg` from the distribution.
- Windows: put `ffmpeg.exe` next to `fpv-recorder.exe`.

A working hardware H.264 encoder (NVENC, Quick Sync, AMF) is found and used automatically,
otherwise x264.

## Settings file

`~/.config/fpv-recorder/config.toml` on Linux, `%APPDATA%\fpv-recorder\config.toml` on Windows.
The menu writes it; a few keys exist only here:

| Key | Default | Meaning |
|---|---|---|
| `signal_grace_s` | `5.0` | seconds without a picture before a by-signal recording is closed |
| `container` | `"mp4"` | `"mkv"` keeps H.264 recordings as Matroska |
| `encoder` | `"auto"` | `"x264"`, `"nvenc"`, `"qsv"` or `"amf"` forces one |
| `vsync` | `false` | `true` waits for the display refresh (no tearing, up to one refresh more delay) |

## Build

```bash
cargo build --release          # Linux, needs only Rust
cargo test
```

Windows executable from Linux (zig as the linker):

```bash
pip install ziglang cargo-zigbuild
rustup target add x86_64-pc-windows-gnu
cargo zigbuild --release --target x86_64-pc-windows-gnu
```

## Trying it without hardware

```bash
FPV_TEST_SOURCE=pattern FPV_TEST_SCRIPT=live:8,snow:8,black:6,gone:5 cargo run --release
```

shows a generated picture that turns into snow, a black screen and an unplugged device in
turn. `FPV_TEST_SOURCE` may also name a raw `.mjpeg` file. See `src/capture/testsrc.rs`.

## Limits

- Formats: MJPEG, YUYV, UYVY, NV12. A device that offers only H.264 is not supported.
- Interlaced analog video is shown as it arrives (no deinterlacing).
- The stream key is stored in the settings file in plain text and is visible in the process
  list while streaming.
