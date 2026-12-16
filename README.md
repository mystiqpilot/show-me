# Show Me

<img src="assets/icon/show-me.svg" width="96" align="right" alt="Show Me icon">

A bare window that shows a UVC video source (analog 5.8 GHz USB receiver, HDMI capture dongle
on digital goggles, any webcam-class device) with as little delay as possible, and records it:
one file per flight if you want. Windows, Linux and Android. No panels: everything is in the
right-click menu (on a phone: touch and hold).

## Use

| Action | How |
|---|---|
| Menu | right-click |
| Full screen | `F11`, `F` or double-click; `Esc` leaves |
| Record / stop | `R` |
| Split: close this file, start the next without losing a frame | `S` |
| Start / stop the stream (opens its settings while no server is set) | `L` |
| Zoom | mouse wheel, or `1` … `8` for 1x … 8x; `0` back to 1x |
| Statistics (format, real frame rate, delay, signal measures) | `I` |
| Show / hide the overlay on screen | `O` |
| Next thermal palette | `T` |
| Anti-haze: 25, 50, 75, 100 %, off | `H` |
| Focus assist on / off | `P` |
| Motion: highlight, magnify, off | `M` |
| Object detection on / off | `D` |
| Window frame off / on | `B` |
| Move a window without frame | drag with the left button (`Ctrl`+drag while zoomed in); its edges resize it |

**The window says what is going on, the picture stays clean.** The title bar names the state
first, then the app and its version: `● REC 01:15 · LIVE 00:30 — Show Me 0.6.4`. The window
icon carries it too: its dot is grey while nothing records and turns red while recording, and
its screen turns green while the stream is live (amber while it connects). On Linux with
Wayland the system keeps the icon as it is, so the title shows a red 🔴 instead. In full
screen a small red dot in the top right corner shows a recording, with `LIVE` next to it while
streaming. On a phone the picture keeps its `REC` and `LIVE` tags.

**Without frame**: *Window → Hide window frame* (`B`) leaves only the picture, as a video player's
compact mode does. Drag it anywhere with the left button, resize it at its edges and corners;
right-click still opens the menu, double-click still switches full screen. *Always on top*
(same menu) keeps it over other windows (not on Wayland, which does not let apps ask for it). *Fit window
to picture* takes the black bars away.

**Zoom**: the mouse wheel (or `1` … `8`) zooms into the picture up to 8x, `0` or *Picture →
Zoom → Reset zoom* goes back. *Picture → Zoom* picks how it follows the mouse:

- *Drag to move* (default): the wheel zooms around the pointer, dragging moves the zoomed
  picture. In a window without frame a drag then moves the picture, not the window: `Ctrl`+drag
  moves the window, and at 1x a drag moves it as always.
- *Follows the pointer*: the zoomed picture follows the mouse; at an edge of the window you
  see that edge of the picture.
- *Magnifier lens*: a round lens at the pointer, the rest of the picture stays as it is.

*Zoom in the stream* (on by default) sends viewers what the window shows; *Zoom in
recordings* (off by default) does the same for recordings, which are then always re-encoded.
On a phone two fingers zoom and a drag moves the zoomed picture.

**Your own images** (logo, crosshair, frame): *Overlay → Images…* adds PNG, JPEG or WebP
files (PNG and WebP keep their transparency). While that dialog is open, drag an image on the
picture to move it and turn the mouse wheel over it to change its size (on a phone: drag, and
two fingers for the size); clear parts of an image let a press through to the image below.
Each image has its own opacity and can be hidden. The dialog has its own switches for the
screen, the stream (on by default) and recordings (off by default; such recordings are
re-encoded). The images stay over the picture as placed, also when it is zoomed, and under
the callsign and clock.

**When the device goes away** (cable pulled, receiver restarted), the last picture stays on
screen with an amber outline and *Picture frozen for N s*, and the app picks the device up again
as soon as it is back. A stream keeps going with the frozen picture, marked by a thin amber
frame and the same note, so viewers stay connected. A recording started by hand is closed as a
complete file and goes on in a new file once the device is back (`R` while waiting cancels
that); automatic recording follows its own rule.

**Language**: Ukrainian or English, in the menu under *Language*. The first start follows the
system: Ukrainian for Ukrainian and Russian systems, English otherwise.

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

**Overlay (OSD)**: a callsign badge in a corner of the picture, in the format of the usual OSD
callsign badges (Fira Sans ExtraBold on a rounded, semi-transparent background with a border),
and if wanted a clock (time, or date and time) in the same style in another corner.
*Overlay settings…* sets the text, the clock, the corners, the size, the background opacity,
the corner rounding, the border width and the text, background and border colours; every
change shows at once, and *Reset to defaults* brings back yellow text on black at 68.3 % with a
red border. Where it goes:

- the window, while *Show on screen* is on (`O`);
- the stream, while *Show in the stream* is on (the default);
- recordings get it as a subtitle file next to the video (`<name>.ass`), which players such as
  VLC, mpv or MPC-HC show over the video by themselves and can switch off; the badge is drawn
  as graphics, so it looks like the one on screen. *Burn into recordings* paints it into the
  video instead (the recording is then always re-encoded, also with *Original* quality).

**Picture** (menu): *Picture settings…* (brightness, contrast, anti-haze strength), a *Thermal
palette* that turns the picture into grey levels and colours them as thermal cameras do (White
hot, Black hot, Ironbow, Rainbow, Rainbow HC, Lava, Arctic, Sepia; `T` steps through them), a
custom *Shader*, *Focus assist* with its *Peaking colour*, *Anti-haze* and *Motion*. All of them change
the window and the stream; **recordings keep the camera's own picture**.

**Focus assist** (`P`): for setting a lens. The sharpest edges of the picture glow in a colour
(peaking; red, yellow, green, cyan or white under *Picture → Peaking colour*), and a meter in the
bottom left corner shows how sharp the middle of the picture is (the part between the four
corner marks), against the best value seen: turn the lens until the bar is full and green.
Zoom in to measure a smaller part. A click on the meter starts the best value over. The number
counts edges above the picture's noise (Tenengrad), so it means something only against itself:
it changes with the scene and the light. Peaking reaches the stream too; the meter stays in the
window.

**Motion** (`M`), for a camera standing still. *Highlight what moves* learns the still scene and
how much each part of it usually wavers (water, leaves, noise), then marks in yellow what differs
from it by more; something that stops, or the place a thing left, fades out within a second or
two. *Magnify small movements* raises slow changes of brightness (about 0.5 to 4 per second), so
swaying, breathing or a slight drift shows larger; big movements pass as they are, with a short
trail. The strength (sensitivity for the first, gain for the second) is a slider in *Picture
settings*. The window and the stream each keep their own picture of the scene, so turning motion
on or changing the source starts it over.

**Anti-haze** (`H`, or *Picture → Anti-haze* with 25 to 100 %): for fog, haze and smoke. It
first takes the veil off (the dark-channel prior: it estimates the haze's colour and how thick
it is across the picture), then brings up local contrast on brightness with a curve per part of
the picture, raising fine detail as much as the curve raises contrast but leaving alone what is
no bigger than the noise and big edges (no halos). One strength drives both. It runs on the
graphics card; its measurements come from a small copy of the picture on a thread of their own,
so the live picture never waits for them. On a clear picture 25 % is plenty.

**Detection** (`D`, or *Detection → Detect objects*): a detection model finds objects in the
picture and boxes them, with the class and how sure the model is (`cat 97 %`). *Boxes in the
window* and *Boxes in the stream* choose where they show; recordings keep the camera's picture.
*Sound on detection* (off by default, remembered) plays a short two-note chime when boxes appear
after none were there, or a class that was gone for two seconds (longer with a slow model) comes
back, at most once every four seconds; nothing sounds while the same things stay in view. In the settings file, `[detect]` has
`sound` (`false`), `sound_classes` (comma-separated class names that may sound, e.g. `"person, car"`;
empty: every shown box, default empty) and `sound_volume` (0 to 1, `0.6`). On Linux the sound goes
through ALSA (`SHOWME_SOUND_DEVICE` picks another device than `default`); without a sound device
it stays silent.
*Detection settings…* takes the model, which classes to show (`person, car`; empty: all) and
the least score. The model is a Hugging Face model id (`owner/name`) with ONNX files, a `.onnx`
file or a folder; a Hub model is downloaded once into the cache folder (`show-me/models`) and
used from there, also offline. The id filled in, `onnx-community/rtdetr_v2_r18vd-ONNX`, is the
ONNX copy of RT-DETRv2 (R18, Apache-2.0), which knows the 80 everyday COCO classes; smaller and
faster ones are, for example, `onnx-community/dfine_n_coco-ONNX` and `onnx-community/dfine_s_coco-ONNX`.

Models of the Hub's object-detection kind work as they are: DETR, Conditional and Deformable
DETR, RT-DETR, D-FINE, YOLOS, Table Transformer and others that give `logits` and `pred_boxes`
(their `config.json` names the classes, `preprocessor_config.json` the input size). YOLO models
exported to ONNX work too, raw (one row of scores per class) or end to end, with their class
names from the model's own `names`. A repository with several `.onnx` files uses
`onnx/model.onnx`; `file` in the settings file picks another (`onnx/model_int8.onnx`). Each model
has its own licence: Ultralytics' YOLO models, for example, are AGPL-3.0.

Detection runs on the processor on a thread of its own, always on the newest picture, so a slow
model draws its boxes less often and a little late but never holds up the live picture. It
needs ONNX Runtime, a library loaded only when detection is turned on: without detection the
program loads nothing of it. Every release file carries it (`onnxruntime\onnxruntime.dll` on
Windows, `libonnxruntime.so.1` beside the program or in `lib/show-me` next to its `bin` folder
on Linux, inside the APK on Android); `SHOWME_ONNXRUNTIME` names another copy, and one the
system has is used last. On Windows it needs the Microsoft Visual C++ runtime: the installed
one when it is at least as new as the copy in the portable zip's `onnxruntime` folder, else that
copy. Without them detection says so and the rest works as before. The model itself is not in the release files:
it downloads the first time detection is turned on, once.

**Shaders**: picture effects that run on the graphics card. They live in a `shaders` folder
next to the settings file (*Open shaders folder* in the menu), which starts with the built-in
palettes and brightness/contrast as editable examples. Two kinds of file:

- `.glsl`: a single-pass Shadertoy "Image" shader, `mainImage(out vec4 fragColor, in vec2
  fragCoord)` with `iChannel0` (the camera), `iResolution`, `iTime`, `iTimeDelta`, `iFrame`,
  `iFrameRate`, `iMouse` (pointer while the left button is held) and `iDate`, so most effects
  from shadertoy.com that use one input run as they are;
- `.wgsl`: `fn main_image(frag_coord: vec2f) -> vec4f` with `channel0`, `channel0_sampler` and
  `inputs`.

A shader is reloaded as soon as its file is saved; a mistake shows as a message with the line
number, and the picture goes on without the effect. The folder's `README.txt` has the details.

**Streaming** (RTMP/RTMPS): *Stream settings → Server and key…* takes the server URL
(for example `rtmps://a.rtmps.youtube.com/live2`) and the stream key once, then
*Start streaming* / *Stop streaming*. *Stream settings* also offers bitrates from 1000 to
3500 kbit/s in one click (any other value in the dialog); a running stream reconnects at
the new rate at once.
The stream is H.264 Constrained Baseline without B-frames, so services that play it to
viewers over WebRTC can pass it through unchanged; if such a service asks which codec the
incoming stream has, choose H.264.

The stream is made for links whose speed swings and drops out, such as a satellite or mobile
uplink: it is sent as 720p (smaller sources as they are) at up to 30 fps (a 60 fps source
streams at 30, a 50 fps one at 25), with a keyframe every 2 seconds and only a few frames
of queue, so a slow moment costs a few dropped frames instead of seconds of delay. A
connection that stalls for 5 seconds is closed and a new one made 2 seconds later. The
default bitrate is 1500 kbit/s, which keeps the picture moving even when the link is weak;
up to 2500 gives a sharper picture on a link that is good all the time.

## Graphics

The window draws through wgpu and needs DirectX 12, Vulkan or OpenGL 3.3 (on a phone Vulkan
or OpenGL ES 3.0). A Windows PC whose graphics driver offers Vulkan draws through Vulkan,
otherwise through DirectX 12. When the first graphics adapter cannot draw the window, Show Me
on Windows tries the next: the other graphics cards, then WARP, the software renderer that
comes with Windows (it works without a graphics card, in a virtual machine for example, but
slowly), then OpenGL. When none can, a message says what was tried and the program ends.
`SHOWME_GPU=software` starts it on a software renderer straight away (WARP; on Linux lavapipe
or llvmpipe).

## ffmpeg

Recording and streaming are done by `ffmpeg`, which the app starts in the background. The
picture itself does not need it.

- Linux: the AppImage has its own `ffmpeg`, built for what Show Me needs (x264, NVENC and AMF
  H.264, PulseAudio input, RTMP/RTMPS). It needs the PulseAudio client library
  (`libpulse.so.0`), which desktop systems have, PipeWire ones too. With the `.tar.gz`
  package, install `ffmpeg` from the distribution.
- Windows: the portable zip (`show-me-<version>-windows-x86_64.zip`) has everything the app
  needs: ONNX Runtime with the Visual C++ runtime it needs in an `onnxruntime` folder (loaded
  only for detection), and next to `show-me.exe` an `ffmpeg.exe`, built for what Show Me needs (x264, NVENC and AMF H.264, RTMP/RTMPS; no
  Quick Sync). Without it, put any `ffmpeg.exe` there (an unpacked ffmpeg archive in a folder
  there works too), or install it with `winget install ffmpeg`, Scoop or Chocolatey. The one
  next to the app is used first. The app also finds an ffmpeg installed while it is running,
  without a restart. The `-winget.zip` is the same program without `ffmpeg.exe` and the Visual
  C++ runtime, for the winget package, which installs ffmpeg (`Gyan.FFmpeg`) and the runtime
  (`Microsoft.VCRedist.2015+.x64`) with it.
- Anywhere else: `ffmpeg = 'D:\tools\ffmpeg.exe'` in the settings file (single quotes keep the backslashes).

A working hardware H.264 encoder (NVENC, Quick Sync, AMF) is found and used automatically,
otherwise x264.

## Linux: AppImage or package

`show-me-<version>-x86_64.AppImage` is the whole program in one file, ffmpeg and ONNX Runtime
included. Make it
executable and start it:

```bash
chmod +x show-me-*-x86_64.AppImage
./show-me-*-x86_64.AppImage
```

It runs on glibc 2.31 and newer (Ubuntu 20.04 and later) without installing anything; systems
without FUSE can start it with `--appimage-extract-and-run`. It carries update information, so
AppImageUpdate or AppImageLauncher can update it from the GitHub releases; AppImageLauncher
also puts it into the application menu.

The `.tar.gz` package has the program with ONNX Runtime (`libonnxruntime.so.1`),
`show-me.desktop` and `show-me.png` beside it (ffmpeg comes from the distribution). To get Show Me into the application menu, and its icon
onto the window under Wayland:

```bash
install -Dm755 show-me ~/.local/bin/show-me
install -Dm644 libonnxruntime.so.1 ~/.local/lib/show-me/libonnxruntime.so.1
install -Dm644 show-me.png ~/.local/share/icons/hicolor/256x256/apps/show-me.png
install -Dm644 show-me.desktop ~/.local/share/applications/show-me.desktop
```

## Android

The same app with the receiver on the phone's USB port (OTG).

- Touch and hold the picture for the menu; drag to scroll it. Two fingers zoom into the
  picture, a drag then moves it. The phone's back and home keys
  leave the app.
- Recordings go to `Movies/FPV` (Android 11 and newer) and appear in the gallery.
- When the receiver is plugged in, Android asks once whether the app may use it. The camera
  permission the app requests is what Android requires for USB video devices; no built-in
  camera is used.
- ffmpeg is inside the APK. Not there yet: recording sound, recording while the app is in the
  background.

Build (needs the Android SDK with NDK 27.2, `cargo-ndk` and the Rust Android targets):

```bash
android/ffmpeg/build.sh        # once: ffmpeg for Android (FFmpeg, x264, mbedTLS from source)
android/build.sh               # Rust library for arm64-v8a and x86_64, then the debug APK
```

The APK is `android/app/build/outputs/apk/debug/app-debug.apk`.

## Settings file

`~/.config/show-me/config.toml` on Linux, `%APPDATA%\show-me\config.toml` on Windows.
The menu writes it; a few keys exist only here:

| Key | Default | Meaning |
|---|---|---|
| `signal_grace_s` | `5.0` | seconds without a picture before a by-signal recording is closed |
| `container` | `"mp4"` | `"mkv"` keeps H.264 recordings as Matroska |
| `encoder` | `"auto"` | `"x264"`, `"nvenc"`, `"qsv"` or `"amf"` forces one |
| `ffmpeg` | `""` | the ffmpeg program or its folder, when it is not in a usual place |
| `vsync` | `false` | `true` waits for the display refresh (no tearing, up to one refresh more delay) |
| `language` | `"auto"` | `"uk"` or `"en"`; `"auto"` follows the system (also set by the menu) |

The overlay lives in an `[overlay]` table of the same file (`text`, `show`, `position`,
`size`, `opacity`, `radius`, `border`, `text_color`, `bg_color`, `border_color`, `clock`,
`clock_position`, `in_stream`, `in_recordings`, `subtitles`). `radius` and `border` are in
pixels of the 228 px tall badge template, so values from a badge made elsewhere give the same
look. Brightness, contrast and palette are in a `[look]` table, anti-haze in `[haze]`
(`strength`, 0 to 100), focus assist in `[focus]` (`on`, `colour`), motion in `[motion]` (`mode` off, highlight or
magnify, `strength` 0 to 100, `colour` of the marks), detection in `[detect]` (`on`, `model`,
`file`, `classes`, `score` 0 to 100, `in_window`, `in_stream`, `sound`, `sound_classes`, `sound_volume`), the chosen shader in `shader`,
the zoom in a `[zoom]` table (`mode` = `"drag"`, `"follow"` or `"lens"`, `in_stream`,
`in_recordings`), the images in `[images]` (`show`, `in_stream`, `in_recordings`) with one
`[[images.items]]` table each (`path`, `show`, `x` and `y` of its centre and `width`, as
fractions of the picture, `opacity` in percent). A changed image file is read again while
the app runs. On a phone picked images are copied into the app's own folder.
The window's place and size are kept by the app itself (`app.ron` in the user data folder).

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

The release files are made by `tools/release.sh`, which GitHub Actions runs for every version
tag (`.github/workflows/release.yml`); the files land in a draft release. Release APKs are
signed with Show Me's own key; a build signed with another key cannot update an installed
release.

Object detection needs ONNX Runtime beside the program (on Windows in an `onnxruntime` folder
there); `tools/onnxruntime.sh linux windows android` fetches Microsoft's official build (MIT,
checked against pinned hashes) into the build folders and the Android library folder, and
`vcruntime` adds the Visual C++ runtime DLLs it needs on Windows from Microsoft's
redistributable. `tools/release.sh` runs it and puts both into
the release files.

## Trying it without hardware

```bash
SHOWME_TEST_SOURCE=pattern SHOWME_TEST_SCRIPT=live:8,snow:8,black:6,gone:5 cargo run --release
```

shows a generated picture that turns into snow, a black screen and an unplugged device in
turn. `SHOWME_TEST_SOURCE` may also name a raw `.mjpeg` file. See `src/capture/testsrc.rs`.

## Licence

Show Me is free software under the GNU General Public License, version 3 or (at your option)
any later version: see `LICENSE`.

## Third-party parts

- libuvc 0.0.7 (BSD) in `third_party/libuvc` and libusb (LGPL-2.1, built by the `libusb1-sys`
  crate) read the USB receiver on Android.
- nokhwa-bindings-windows 0.4.6 (Apache-2.0) in `third_party/nokhwa-bindings-windows`, with
  one change so that an unplugged camera ends the read instead of hanging it (`VENDORED.md`).
- The Android APK carries an ffmpeg program built with x264 (GPL) and mbedTLS (Apache-2.0)
  by `android/ffmpeg/build.sh`.
- The portable Windows zip carries an `ffmpeg.exe` built with x264 and the NVENC and AMF
  headers (MIT) by `tools/ffmpeg-windows.sh`, from the same ffmpeg and x264 sources.
- The Linux AppImage carries an ffmpeg built with x264, mbedTLS and the NVENC and AMF headers
  by `tools/ffmpeg-linux.sh`, from the same sources; it is packed with appimagetool and the
  AppImage runtime (MIT).
- Every release file carries Microsoft's ONNX Runtime 1.32.0 (MIT) for object detection, with
  its licence and third-party notices; the portable Windows zip also carries Microsoft's Visual
  C++ runtime DLLs (14.52, unchanged from the redistributable) in its `onnxruntime` folder,
  which `onnxruntime.dll` needs.
- `packaging/winget/` has the winget manifests that `tools/release.sh` fills for each release.

## Fonts

The overlay uses Fira Sans ExtraBold 4.301, built into the app. It is licensed under the SIL
Open Font License 1.1: `assets/fonts/OFL.txt`.

The menu's icons are from Phosphor Icons 2.1 (regular), MIT licence
(`assets/fonts/Phosphor-LICENSE.txt`), cut down to the icons used by `tools/menu-icons.sh`.

## Limits

- Formats: MJPEG, YUYV, UYVY, NV12 (Windows: no UYVY). A device that offers only H.264 is not
  supported.
- Interlaced analog video is shown as it arrives (no deinterlacing).
- The stream key is stored in the settings file in plain text and is visible in the process
  list while streaming.
- Shaders: one pass and one input; Shadertoy's buffers, extra channels, keyboard and sound
  inputs are not there. On a phone only the shaders that come with the app can be picked.
- Android writes no OSD subtitle file next to recordings: the system allows only media files
  in the Movies folder.
