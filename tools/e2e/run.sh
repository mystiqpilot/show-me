#!/bin/bash
# End-to-end runs of the release binary against the built-in test source, in
# a hidden nested KWin session: nothing appears on the desktop, no sound.
#
#   tools/e2e/run.sh signal|manual|chunks|mjpeg|original|stream|overlay|shader|look|burnin|unplug|window|window-x11|ukrainian|zoom|zoom-follow|zoom-lens|images|haze|focus|motion|detect|detect-sound|toolswitch
#
# Results land in target/e2e/<run>/: app.log, screenshots, rec/.
# SHOWME_E2E_ENCODER=auto lets the app pick a hardware encoder (default x264).
# SHOWME_E2E_BIN=<program> tests another build than target/release/show-me.
# SHOWME_E2E_PYTHON=<python with pywayland> for the window runs (tools/e2e/wldrive.py).
run="${1:?run name}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/target/e2e/$run"
src="$root/target/e2e-src"
bin="${SHOWME_E2E_BIN:-$root/target/release/show-me}"
case "$run" in window*|zoom*)
  # Without pywayland every move and resize silently does nothing.
  "${SHOWME_E2E_PYTHON:-python3}" -c 'import pywayland' 2>/dev/null \
    || { echo "the window runs need SHOWME_E2E_PYTHON set to a python with pywayland"; exit 2; } ;;
esac
rm -rf "$out"; mkdir -p "$out/rec" "$out/xdg/config" "$out/xdg/data" "$out/xdg/cache" "$src"

free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }

# A 1080p60 MJPEG stream as a capture dongle would send it, and the same
# without Huffman tables, as many UVC devices do.
make_mjpeg() {
  [ -s "$src/1080p60.mjpeg" ] || ffmpeg -hide_banner -loglevel error -y -f lavfi \
    -i "testsrc2=size=1920x1080:rate=60" -frames:v 240 -c:v mjpeg -q:v 4 -pix_fmt yuvj422p \
    -huffman default -f mjpeg "$src/1080p60.mjpeg"
  [ -s "$src/1080p60-nodht.mjpeg" ] || python3 - "$src/1080p60.mjpeg" "$src/1080p60-nodht.mjpeg" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
segment = b"\xff\xc4\x01\xa2"
parts, pos = [], 0
while True:
    i = data.find(segment, pos)
    if i < 0:
        parts.append(data[pos:]); break
    parts.append(data[pos:i]); pos = i + 2 + 0x1a2
open(sys.argv[2], "wb").write(b"".join(parts))
PY
}

# A 720p30 MJPEG stream under a grey-blue veil, for the anti-haze.
make_hazy() {
  [ -s "$src/720p30-hazy.mjpeg" ] || ffmpeg -hide_banner -loglevel error -y -f lavfi \
    -i "testsrc2=size=1280x720:rate=30" -frames:v 150 \
    -vf "lutrgb=r='val*0.4+170*0.6':g='val*0.4+180*0.6':b='val*0.4+190*0.6',noise=alls=3:allf=t" \
    -c:v mjpeg -q:v 3 -pix_fmt yuvj422p -huffman default -f mjpeg "$src/720p30-hazy.mjpeg"
}

# 720p30 MJPEG whose focus is turned: blurred for 4 s, sharp for 4 s, a
# little soft for 4 s, then again.
make_focus() {
  [ -s "$src/720p30-focus.mjpeg" ] || ffmpeg -hide_banner -loglevel error -y -f lavfi \
    -i "testsrc2=size=1280x720:rate=30" -frames:v 360 \
    -vf "gblur=sigma=5:enable='lt(t,4)',gblur=sigma=1.2:enable='gte(t,8)'" \
    -c:v mjpeg -q:v 3 -pix_fmt yuvj422p -huffman default -f mjpeg "$src/720p30-focus.mjpeg"
}

# 720p30 MJPEG of a still, slightly noisy grey scene with a small light
# square crossing it slowly, and a smaller one swaying a few pixels.
make_moving() {
  [ -s "$src/720p30-moving.mjpeg" ] || ffmpeg -hide_banner -loglevel error -y \
    -f lavfi -i "color=c=0x60686e:size=1280x720:rate=30" \
    -f lavfi -i "color=c=0xd8d8d0:size=36x36:rate=30" \
    -f lavfi -i "color=c=0x8a9096:size=60x60:rate=30" \
    -filter_complex "[0][1]overlay=x='100+45*t':y=330[a];[a][2]overlay=x='900+3*sin(2*PI*1.2*t)':y=200,noise=alls=6:allf=t,format=yuvj422p" \
    -frames:v 450 -c:v mjpeg -q:v 3 -huffman default -f mjpeg "$src/720p30-moving.mjpeg"
}

# 720p30 MJPEG of a still photo with everyday objects (two cats, remotes, a
# couch: COCO val2017 39769, CC BY 4.0, for local runs only).
make_cats() {
  [ -s "$src/cats.jpg" ] || curl -sSfL -o "$src/cats.jpg" http://images.cocodataset.org/val2017/000000039769.jpg
  [ -s "$src/720p30-cats.mjpeg" ] || ffmpeg -hide_banner -loglevel error -y -loop 1 -i "$src/cats.jpg" \
    -vf "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2,format=yuvj422p" \
    -r 30 -frames:v 300 -c:v mjpeg -q:v 3 -huffman default -f mjpeg "$src/720p30-cats.mjpeg"
}

source=pattern; fps=30; script='live:600'; xw="--xwayland"; limit=60; extra=""
# The app follows the system's language: English unless a run asks otherwise.
locale='LANG=en_US.UTF-8'
case "$run" in
  signal)   cfg='auto_record = "signal"
signal_grace_s = 3.0'; script='live:8,snow:8,live:60'; xw="" ;;
  manual)   cfg='auto_record = "off"' ;;
  chunks)   cfg='auto_record = "connect"
split_minutes = 1'; script='live:70,gone:6,live:600'; limit=140 ;;
  mjpeg)    make_mjpeg; source="$src/1080p60.mjpeg"; fps=60; cfg='auto_record = "connect"' ;;
  original) make_mjpeg; source="$src/1080p60-nodht.mjpeg"; fps=60
            cfg='auto_record = "connect"
quality = "original"' ;;
  stream)   rtmp_port=$(free_port); tls_port=$(free_port)
            openssl req -x509 -newkey rsa:2048 -nodes -keyout "$out/key.pem" -out "$out/cert.pem" \
              -days 1 -subj "/CN=127.0.0.1" >/dev/null 2>&1
            cfg="stream_url = \"rtmps://127.0.0.1:$tls_port/live\"
stream_key = \"testkey\"
stream_kbps = 2500" ;;
  overlay)  cfg='auto_record = "connect"'
            extra='
[overlay]
text = "Тест 07"' ;;
  shader)   rtmp_port=$(free_port)
            cfg="stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\"
stream_kbps = 2500
shader = \"thermal-ironbow.glsl\""
            extra='
[overlay]
text = "Тест 07"
clock = "time"' ;;
  look)     cfg='auto_record = "connect"'
            extra='
[overlay]
text = "Тест 07"
clock = "date-time"
in_recordings = false
subtitles = true' ;;
  burnin)   cfg='auto_record = "connect"'
            extra='
[overlay]
text = "Тест 07"
clock = "time"
in_recordings = true
[look]
palette = "ironbow"' ;;
  unplug)   rtmp_port=$(free_port)
            cfg="auto_record = \"off\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\"
stream_kbps = 1500"; script='live:8,gone:8,live:600' ;;
  window)   cfg='auto_record = "off"
aspect = "16:9"'; xw="" ;;               # the picture fills the window: its box is the window
  window-x11) cfg='auto_record = "off"
aspect = "16:9"' ;;
  zoom)     rtmp_port=$(free_port)
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""; xw=""
            extra='
[zoom]
mode = "drag"' ;;
  zoom-follow) cfg='auto_record = "off"
aspect = "16:9"'; xw=""
            extra='
[zoom]
mode = "follow"' ;;
  zoom-lens) cfg='auto_record = "off"
aspect = "16:9"'; xw=""
            extra='
[zoom]
mode = "lens"
in_recordings = true' ;;
  images)   rtmp_port=$(free_port)
            # A logo with soft transparent edges, and a crosshair over the whole picture.
            python3 - "$out" <<'PY'
import sys
from PIL import Image, ImageDraw
out = sys.argv[1]
logo = Image.new("RGBA", (240, 120), (0, 0, 0, 0))
d = ImageDraw.Draw(logo)
d.rounded_rectangle((4, 4, 236, 116), 28, fill=(230, 40, 40, 220), outline=(255, 255, 255, 255), width=6)
d.text((70, 45), "LOGO", fill=(255, 255, 255, 255), font_size=36)
logo.save(f"{out}/logo.png")
cross = Image.new("RGBA", (640, 360), (0, 0, 0, 0))
d = ImageDraw.Draw(cross)
d.line((320, 60, 320, 300), fill=(0, 255, 0, 255), width=4)
d.line((140, 180, 500, 180), fill=(0, 255, 0, 255), width=4)
d.ellipse((260, 120, 380, 240), outline=(0, 255, 0, 255), width=4)
cross.save(f"{out}/cross.png")
PY
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""
            extra="
[images]
show = true
in_stream = true
in_recordings = true
[[images.items]]
path = \"$out/logo.png\"
x = 0.15
y = 0.2
width = 0.2
opacity = 90.0
[[images.items]]
path = \"$out/cross.png\"
x = 0.5
y = 0.5
width = 1.0" ;;
  haze)     make_hazy; source="$src/720p30-hazy.mjpeg"; rtmp_port=$(free_port)
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""
            extra='
[haze]
strength = 0' ;;
  motion)   make_moving; source="$src/720p30-moving.mjpeg"; rtmp_port=$(free_port)
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""
            extra='
[motion]
strength = 50' ;;
  detect)   make_cats; source="$src/720p30-cats.mjpeg"; rtmp_port=$(free_port); limit=400
            # The model is fetched once into target/e2e-src/models and kept.
            mkdir -p "$src/models" "$out/xdg/cache/show-me"; ln -s "$src/models" "$out/xdg/cache/show-me/models"
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""
            extra='
[detect]
on = false' ;;
  detect-sound) make_cats; source="$src/720p30-cats.mjpeg"; limit=400
            # The same model as `detect`; ALSA's null device takes the chime (nothing is heard).
            mkdir -p "$src/models" "$out/xdg/cache/show-me"; ln -s "$src/models" "$out/xdg/cache/show-me/models"
            cfg='auto_record = "off"'
            extra='
[detect]
on = true
sound = true
sound_classes = "cat"' ;;
  focus)    make_focus; source="$src/720p30-focus.mjpeg"; rtmp_port=$(free_port)
            cfg="auto_record = \"off\"
aspect = \"16:9\"
stream_url = \"rtmp://127.0.0.1:$rtmp_port/live\"
stream_key = \"testkey\""
            extra='
[focus]
colour = "red"' ;;
  toolswitch) cfg='auto_record = "off"' ;;   # the moving test pattern
  ukrainian) cfg='auto_record = "off"'; script='live:10,gone:600'
            locale='LANG=ru_RU.UTF-8' ;;   # Russian systems get Ukrainian too
  *) echo "unknown run"; exit 2 ;;
esac
printf '%s\nshow_stats = true\nrecord_dir = "%s"\nencoder = "%s"\n%s\n' \
  "$cfg" "$out/rec" "${SHOWME_E2E_ENCODER:-x264}" "$extra" > "$out/config.toml"

cat > "$out/session.sh" <<SESSION
#!/bin/bash
cd "$out"
export SHOWME_CONFIG="$out/config.toml" SHOWME_TEST_SOURCE="$source" SHOWME_TEST_FPS=$fps SHOWME_TEST_SCRIPT="$script" SHOWME_LOG=debug
unset LANGUAGE LC_ALL LC_MESSAGES; export $locale
# SHOWME_E2E_GRAB=1 takes X11 windows' shots through X instead of KWin's
# screenshot plugin, which crashes the virtual KWin 6.8.4 (2026-12-09).
if [ -n "\$SHOWME_E2E_GRAB" ]; then
  shot() { python3 "$root/tools/e2e/xdrive.py" grab "$out/\$1.png"; }
else
  shot() { QT_QPA_PLATFORM=wayland spectacle -b -n -f -o "$out/\$1.png" >/dev/null 2>&1; }
fi
x() { python3 "$root/tools/e2e/xdrive.py" "\$@"; }
w() { SHOWME_E2E_OUT="$out" "${SHOWME_E2E_PYTHON:-python3}" "$root/tools/e2e/wldrive.py" "\$@"; }
box() { shot "\$1"; python3 "$root/tools/e2e/bbox.py" "$out/\$1.png" | tee "box-\$1.txt"; }
start_x11() { env -u WAYLAND_DISPLAY "$bin" > app.log 2>&1 & app=\$!; x wait; }
case "$run" in
  signal)
    "$bin" > app.log 2>&1 & app=\$!     # native Wayland
    sleep 5; shot live-recording
    sleep 8; shot no-signal            # t=13: snow since 8 s, file closed at 11 s
    sleep 5                            # t=18: second flight recording since ~16.6 s
    kill -TERM \$app; wait \$app        # a polite kill completes the file as MP4
    "$bin" > app2.log 2>&1 & app=\$!
    sleep 5
    kill -KILL \$app; wait \$app        # a hard kill must still leave a playable MKV
    sleep 2 ;;
  manual)
    start_x11; sleep 2
    x key r; sleep 3                   # record
    x key s; sleep 2; shot after-split # split without a gap
    x rclick 0.3 0.3; sleep 1; shot menu
    x move 0.34 0.365; sleep 1; shot submenu
    x key Escape; sleep 0.5; x click 0.9 0.9; sleep 1
    x key r; sleep 2; shot saved       # stop
    x key F11; sleep 1.5; shot fullscreen
    x close; wait \$app ;;
  chunks)
    start_x11; sleep 66; shot after-chunk  # second file since ~61 s
    sleep 8; shot device-gone              # device unplugged at 70 s
    sleep 10; shot device-back             # back at 76 s, third file
    x close; wait \$app ;;
  mjpeg|original|burnin)
    start_x11; sleep 9; shot recording
    x close; wait \$app ;;
  overlay)
    start_x11; sleep 5; shot badge           # badge top left, REC and statistics below it
    x key o; sleep 1; shot hidden            # O hides it
    x key o; sleep 0.5
    x rclick 0.3 0.05; sleep 1; shot menu
    x move 0.354 0.711; sleep 0.5; x move 0.62 0.711; sleep 0.3   # "Overlay"
    x click 0.62 0.754; sleep 1.5; shot settings   # "Overlay settings…"
    x key Escape; sleep 1
    x close; wait \$app ;;
  shader)
    # The examples are installed next to the settings file at start.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 3; shot effect                  # ironbow from the GLSL example
    x rclick 0.3 0.05; sleep 1
    x click 0.354 0.433; sleep 6; shot streaming     # "Start streaming"
    cp shaders/thermal-ironbow.glsl shaders/ironbow.bak
    printf 'vec3 broken(\n' >> shaders/thermal-ironbow.glsl; sleep 2.5; shot shader-error
    cp shaders/ironbow.bak shaders/thermal-ironbow.glsl; sleep 2.5; shot restored
    x rclick 0.3 0.05; sleep 1; shot menu
    x move 0.344 0.668; sleep 1; shot picture-menu   # Picture
    x move 0.62 0.668; sleep 0.3; x move 0.62 0.711; sleep 1; shot palette-menu   # Thermal palette
    x move 0.62 0.754; sleep 1; shot shader-menu     # Shader
    x key Escape; sleep 0.5; x key Escape; sleep 0.5; x key Escape; sleep 0.5
    x close; wait \$app
    wait \$server ;;
  look)
    start_x11; sleep 3; shot plain
    x key t; sleep 1; shot palette-1                 # T: next thermal palette
    x key t; sleep 1; shot palette-2
    x rclick 0.3 0.05; sleep 1
    x move 0.344 0.668; sleep 0.7; x move 0.62 0.668; sleep 0.5
    x click 0.62 0.668; sleep 1.5; shot picture-dialog   # "Picture settings…"
    x key Escape; sleep 1
    x close; wait \$app ;;
  stream)
    # A local RTMPS endpoint: TLS ends in socat, ffmpeg takes the RTMP publish;
    # a second listener takes the stream again after the bitrate change.
    ( for f in received received-2; do
        ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
          -c copy -y "$out/\$f.flv"
      done ) > server.log 2>&1 & server=\$!
    socat "OPENSSL-LISTEN:$tls_port,bind=127.0.0.1,reuseaddr,fork,cert=$out/cert.pem,key=$out/key.pem,verify=0" \
      "TCP:127.0.0.1:$rtmp_port" > socat.log 2>&1 & tls=\$!
    start_x11; sleep 2
    x rclick 0.3 0.05; sleep 1; shot menu
    x click 0.354 0.433; sleep 9; shot streaming   # "Start streaming"
    x rclick 0.3 0.05; sleep 1
    x move 0.354 0.476; sleep 0.3; x move 0.5 0.476; sleep 1; shot stream-menu   # "Stream settings"
    x click 0.615 0.654; sleep 8; shot restreaming   # "2000 kbit/s": reconnects at that rate
    x close; wait \$app
    wait \$server; kill \$tls 2>/dev/null ;;
  unplug)
    # Recording by hand and streaming when the device goes for 8 s and comes back:
    # the picture freezes with an outline and a timer, the stream goes on with
    # the frozen picture, the recording goes on in a new file.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 1; x title > title-idle.txt
    x key r; sleep 0.5
    x rclick 0.3 0.05; sleep 1; x click 0.354 0.433   # "Start streaming"
    sleep 3.5; x title > title-live.txt; shot live     # t≈7
    sleep 5; x title > title-gone.txt; shot frozen     # t≈12: gone since 8 s
    sleep 3; shot frozen-later                         # t≈15
    sleep 6; x title > title-back.txt; shot back       # t≈21: back at 16 s, new file
    sleep 2; x close; wait \$app
    wait \$server ;;
  window|window-x11)
    # Pointer and keys through KWin (wldrive.py), as a real mouse: KWin has to
    # see the button held to move or resize a window for the app.
    if [ "$run" = window ]; then "$bin" > app.log 2>&1 & app=\$!; sleep 3   # native Wayland
    else start_x11; sleep 2; x title > title.txt; fi
    shot framed
    w key 48; sleep 1.5                                   # B: no frame
    read x0 y0 x1 y1 < <(box frameless)
    # The right edge resizes it (on Wayland the window keeps the frame's height
    # without it: black bars above and below, the sides are the picture's).
    w drag \$(( x1 - 2 )) \$(( (y0 + y1) / 2 )) -160 0; sleep 1
    read x0 y0 x1 y1 < <(box resized)
    w drag \$(( (x0 + x1) / 2 )) \$(( (y0 + y1) / 2 )) 120 60; sleep 1   # left-drag moves it
    read x0 y0 x1 y1 < <(box dragged)
    cx=\$(( (x0 + x1) / 2 )); cy=\$(( (y0 + y1) / 2 ))
    w rclick \$cx \$cy; sleep 1; shot menu-frameless           # right-click: the menu
    w key 1; sleep 0.7
    w dclick \$cx \$cy; sleep 1.5; box fullscreen > /dev/null  # double-click: full screen
    w key 19; sleep 2; shot fullscreen-recording            # a red dot in the corner
    w key 19; sleep 1
    w dclick 550 350; sleep 1.5; box windowed > /dev/null   # and back
    kill -TERM \$app; wait \$app ;;
  zoom)
    # Drag mode in a frameless window: at 1x a drag moves the window, zoomed
    # in it pans the picture and Ctrl+drag moves the window; 0 goes back.
    # The stream (started with L) carries the zoom.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    "$bin" > app.log 2>&1 & app=\$!; sleep 3          # native Wayland
    w key 38; sleep 1                                   # L: the stream starts
    w key 48; sleep 1.5                                 # B: no frame
    read x0 y0 x1 y1 < <(box start)
    w drag \$(( (x0 + x1) / 2 )) \$(( (y0 + y1) / 2 )) -60 -40; sleep 1
    read x0 y0 x1 y1 < <(box whole)                   # at 1x a drag moves the window
    cx=\$(( (x0 + x1) / 2 )); cy=\$(( (y0 + y1) / 2 ))
    w wheel \$(( x0 + (x1 - x0) / 4 )) \$(( y0 + (y1 - y0) / 4 )) -150; sleep 1.5
    read x0 y0 x1 y1 < <(box wheel-zoomed)            # zoomed around the top left quarter
    w drag \$cx \$cy 120 60; sleep 1
    read x0 y0 x1 y1 < <(box panned)                  # the window must not have moved
    w ctrldrag \$cx \$cy 80 40; sleep 1
    read x0 y0 x1 y1 < <(box ctrl-moved)              # Ctrl+drag moved the window
    cx=\$(( (x0 + x1) / 2 )); cy=\$(( (y0 + y1) / 2 ))
    w move \$cx \$cy; w key 5; sleep 3; shot key-4x  # 4: 4x around the pointer
    w key 11; sleep 1; shot reset                       # 0: back to 1x
    w drag \$cx \$cy -100 -50; sleep 1
    box moved-at-1x > /dev/null                         # at 1x the drag moves the window
    w key 38; sleep 1                                   # L: the stream stops
    kill -TERM \$app; wait \$app
    wait \$server ;;
  zoom-follow)
    "$bin" > app.log 2>&1 & app=\$!; sleep 3
    w key 38; sleep 1; shot stream-settings             # L without a server: its settings open
    w key 1; sleep 1
    read x0 y0 x1 y1 < <(box whole)
    w move \$(( x0 + 20 )) \$(( y0 + 20 )); w key 4; sleep 1; shot follow-top-left   # 3x
    w move \$(( x1 - 20 )) \$(( y1 - 20 )); sleep 1; shot follow-bottom-right
    kill -TERM \$app; wait \$app ;;
  zoom-lens)
    "$bin" > app.log 2>&1 & app=\$!; sleep 3
    read x0 y0 x1 y1 < <(box whole)
    w move \$(( (x0 + x1) / 2 )) \$(( (y0 + y1) / 2 )); w key 4; sleep 0.5   # a 3x lens
    w key 19; sleep 1; shot lens                        # R: the recording carries the lens
    w move \$(( x0 + (x1 - x0) / 4 )) \$(( y0 + (y1 - y0) / 3 )); sleep 3; shot lens-moved
    w key 19; sleep 1
    kill -TERM \$app; wait \$app ;;
  images)
    # Two images on screen, in the stream and burnt into a recording; the
    # Images dialog moves the logo by a drag and makes it bigger with the wheel.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 2; shot placed
    x key l; sleep 0.5; x key r; sleep 3
    x rclick 0.3 0.05; sleep 1
    x move 0.354 0.711; sleep 0.5; x move 0.62 0.711; sleep 0.3   # "Overlay"
    x click 0.62 0.797; sleep 1.5; shot dialog                     # "Images…"
    x click 0.15 0.2; sleep 0.5                                    # pick the logo
    x drag 0.15 0.2 300 200; sleep 0.5
    x wheel 0.15 0.2 0; x wheel 0.462 0.570 3; sleep 1.5; shot arranged
    x key Escape; sleep 3; shot done
    x key r; sleep 1; x key l; sleep 1
    x close; wait \$app
    wait \$server ;;
  haze)
    # H steps through 25, 50, 75, 100 % and off; the stream carries it.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 3; shot hazy
    x key h; x key h; sleep 2; shot haze-50
    x key h; x key h; sleep 2; shot haze-100
    x key l; sleep 6; x key l; sleep 1                # the stream, at 100 %
    x rclick 0.3 0.05; sleep 1
    x move 0.344 0.668; sleep 0.7; x move 0.62 0.668; sleep 0.3
    x move 0.62 0.883; sleep 1; shot haze-menu        # Picture > Anti-haze
    x key Escape; sleep 0.3; x key Escape; sleep 0.3; x key Escape; sleep 0.5
    x key h; sleep 1.5; shot off                      # after 100 % comes off
    x close; wait \$app
    wait \$server ;;
  motion)
    # M: highlight what moves, then magnify, then off; the stream carries it.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 2; shot still
    x key m; sleep 3; shot highlight
    x key l; sleep 4; x key l; sleep 1                # the stream, highlighted
    x key m; sleep 3; shot magnify
    x rclick 0.3 0.05; sleep 1
    x move 0.344 0.668; sleep 0.7; x move 0.62 0.668; sleep 0.3
    x move 0.62 0.926; sleep 1; shot motion-menu      # Picture > Motion
    x key Escape; sleep 0.3; x key Escape; sleep 0.3; x key Escape; sleep 0.5
    x key m; sleep 1.5; shot off
    x close; wait \$app
    wait \$server ;;
  detect-sound)
    # Detection starts on; the looped cats stay in view: one chime, then silence.
    start_x11; sleep 2
    for i in \$(seq 1 240); do grep -q 'detection: [0-9]* ms' app.log && break; sleep 1; done
    sleep 15; shot sound
    x close; wait \$app ;;
  detect)
    # D turns detection on: the model loads (downloads on the first run),
    # boxes appear in the window and the stream.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 300 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; sleep 2; x key d; sleep 1; shot loading
    for i in \$(seq 1 240); do grep -q 'detection: [0-9]* ms' app.log && break; sleep 1; done
    sleep 2; shot boxes
    x key l; sleep 5; x key l; sleep 1                # the stream, with boxes
    x rclick 0.3 0.05; sleep 1
    x move 0.344 0.71; sleep 1; shot detect-menu      # Detection
    x key Escape; sleep 0.3; x key Escape; sleep 0.5
    x key d; sleep 1.5; shot off
    x close; wait \$app
    wait \$server ;;
  focus)
    # P turns focus assist on; the source's focus goes blurred, sharp, soft.
    ffmpeg -hide_banner -loglevel warning -listen 1 -timeout 40 -i "rtmp://127.0.0.1:$rtmp_port/live/testkey" \
      -c copy -y "$out/received.flv" > server.log 2>&1 & server=\$!
    start_x11; x key p; sleep 1; shot blurred
    x key l; sleep 3.5; shot sharp
    x key l; sleep 3.5; shot soft
    x click 0.15 0.9; sleep 1; shot best-reset          # a click on the meter
    x rclick 0.3 0.05; sleep 1
    x move 0.344 0.668; sleep 0.7; x move 0.62 0.668; sleep 0.3
    x move 0.62 0.840; sleep 1; shot focus-menu        # Picture > Peaking colour
    x key Escape; sleep 0.3; x key Escape; sleep 0.3; x key Escape; sleep 0.5
    x key p; sleep 1; shot off
    x close; wait \$app
    wait \$server ;;
  toolswitch)
    # A tool on, every tool off, another tool on: the picture keeps moving
    # each time (two shots half a second apart must differ).
    start_x11; x key h; sleep 3; shot haze-a; sleep 0.5; shot haze-b
    x key h; x key h; x key h; x key h; sleep 1.5      # 50, 75, 100 %, off
    shot off-a; sleep 0.5; shot off-b
    x key p; sleep 2; shot focus-a; sleep 0.5; shot focus-b
    x key p; sleep 1; x key h; sleep 3; shot haze-again-a; sleep 0.5; shot haze-again-b
    x close; wait \$app ;;
  ukrainian)
    start_x11; sleep 2; x title > title.txt
    x rclick 0.3 0.05; sleep 1; shot menu
    x move 0.354 0.476; sleep 0.3; x move 0.5 0.476; sleep 1; shot stream-menu
    x key Escape; sleep 0.5; x key Escape; sleep 0.5; x click 0.9 0.9; sleep 0.5
    x key r; sleep 7; x title > title-gone.txt; shot frozen           # gone since 10 s
    x close; wait \$app ;;
esac
true
SESSION
chmod +x "$out/session.sh"

unit="showme-e2e-$run-$$"
systemd-run --user --scope -q --unit="$unit" -p MemoryMax=4G -p MemorySwapMax=0 \
  timeout "$limit" env XDG_CONFIG_HOME="$out/xdg/config" XDG_DATA_HOME="$out/xdg/data" \
  XDG_CACHE_HOME="$out/xdg/cache" PULSE_SERVER=none PIPEWIRE_REMOTE=none SHOWME_SOUND_DEVICE=null \
  KWIN_WAYLAND_NO_PERMISSION_CHECKS=1 \
  dbus-run-session -- kwin_wayland --virtual --no-lockscreen --width 1100 --height 700 $xw \
  --socket "wayland-$unit" --exit-with-session "$out/session.sh" > "$out/kwin.log" 2>&1
echo "kwin exit=$?"
systemctl --user stop "$unit.scope" 2>/dev/null; systemctl --user reset-failed "$unit.scope" 2>/dev/null

probe() {
  ffprobe -v error -count_frames -show_entries stream=codec_name,profile,has_b_frames,width,height,r_frame_rate,nb_read_frames:format=duration \
    -of csv=p=0 "$1" 2>&1 | tr '\n' ' '
  echo " $(basename "$1") $(stat -c %s "$1") bytes"
}
# The badge is drawn by the window only: a frame taken from the file must
# not have it. Saved for a look next to the screenshot.
if [ "$run" = shader ] && [ -s "$out/received.flv" ]; then
  # The stream carries the effect: one frame while it ran, one from the broken spell.
  ffmpeg -hide_banner -loglevel error -y -ss 3 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
fi
if [ "$run" = look ] || [ "$run" = burnin ]; then
  # Recordings keep the camera's picture, the OSD comes as a subtitle file.
  for f in "$out"/rec/*.m*; do
    ffmpeg -hide_banner -loglevel error -y -ss 5 -i "$f" -frames:v 1 "$out/frame-from-file.png"
  done
  ls -l "$out"/rec/
  head -30 "$out"/rec/*.ass 2>/dev/null | cut -c1-160
fi
if [ "$run" = overlay ]; then
  for f in "$out"/rec/*.m*; do
    ffmpeg -hide_banner -loglevel error -y -ss 2 -i "$f" -frames:v 1 "$out/frame-from-file.png"
  done
fi
if [ "$run" = zoom ] && [ -s "$out/received.flv" ]; then
  # The stream carried the zoom: one frame a second, to compare with the shots.
  mkdir -p "$out/stream"
  ffmpeg -hide_banner -loglevel error -y -i "$out/received.flv" -vf fps=1 "$out/stream/%02d.png"
fi
if [ "$run" = images ]; then
  [ -s "$out/received.flv" ] && ffmpeg -hide_banner -loglevel error -y -sseof -1.5 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
  for f in "$out"/rec/*.m*; do
    ffmpeg -hide_banner -loglevel error -y -ss 1 -i "$f" -frames:v 1 "$out/frame-from-file.png"
  done
  echo "--- saved images"; grep -A6 'items' "$out/config.toml" | grep -E '^(x|y|width) '
fi
if [ "$run" = zoom-lens ]; then
  for f in "$out"/rec/*.m*; do
    ffmpeg -hide_banner -loglevel error -y -ss 2.5 -i "$f" -frames:v 1 "$out/frame-from-file.png"
  done
fi
if [ "$run" = haze ]; then
  [ -s "$out/received.flv" ] && ffmpeg -hide_banner -loglevel error -y -ss 3 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
  # Brightness spread in the middle of each picture: the veil keeps it low.
  python3 - "$out" <<'PY2'
import sys, os
from PIL import Image, ImageStat
out = sys.argv[1]
for name in ["hazy", "haze-50", "haze-100", "off", "frame-from-stream"]:
    path = os.path.join(out, name + ".png")
    if not os.path.exists(path):
        continue
    im = Image.open(path).convert("L")
    w, h = im.size
    box = im.crop((w // 4, h // 4, 3 * w // 4, 3 * h // 4))
    print(f"spread {name}: {ImageStat.Stat(box).stddev[0]:.1f}")
PY2
fi
if [ "$run" = detect ]; then
  echo "--- detection"; grep -o 'detection model.*\|detection: .*\|ONNX Runtime.*' "$out/app.log" | head -8
  [ -s "$out/received.flv" ] && ffmpeg -hide_banner -loglevel error -y -ss 3 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
fi
if [ "$run" = detect-sound ]; then
  echo "--- detection sound"; echo "chimes: $(grep -c 'detection sound:' "$out/app.log")"; grep 'detection sound' "$out/app.log" | head -5
fi
if [ "$run" = motion ]; then
  [ -s "$out/received.flv" ] && ffmpeg -hide_banner -loglevel error -y -ss 4 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
  python3 - "$out" <<'PY2'
import sys, os
from PIL import Image
out = sys.argv[1]
for name in ["still", "highlight", "magnify", "off", "frame-from-stream"]:
    path = os.path.join(out, name + ".png")
    if os.path.exists(path):
        im = Image.open(path).convert("RGB")
        marked = sum(1 for r, g, b in im.get_flattened_data() if r > 180 and g > 160 and b < 90)
        print(f"marked pixels {name}: {marked}")
PY2
fi
if [ "$run" = focus ]; then
  echo "--- meter"; grep -o 'focus: sharpness.*' "$out/app.log" | head -20
  [ -s "$out/received.flv" ] && ffmpeg -hide_banner -loglevel error -y -ss 2 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
  python3 - "$out" <<'PY2'
import sys, os
from PIL import Image
out = sys.argv[1]
for name in ["blurred", "sharp", "soft", "off", "frame-from-stream"]:
    path = os.path.join(out, name + ".png")
    if os.path.exists(path):
        im = Image.open(path).convert("RGB")
        red = sum(1 for r, g, b in im.getdata() if r > 220 and g < 60 and b < 60)
        print(f"peaking pixels {name}: {red}")
PY2
fi
if [ "$run" = toolswitch ]; then
  python3 - "$out" <<'PY2'
import sys, os
from PIL import Image, ImageChops
out = sys.argv[1]
for name in ["haze", "off", "focus", "haze-again"]:
    a, b = (os.path.join(out, f"{name}-{s}.png") for s in "ab")
    if not (os.path.exists(a) and os.path.exists(b)):
        print(f"{name}: no shots"); continue
    diff = ImageChops.difference(Image.open(a).convert("RGB"), Image.open(b).convert("RGB"))
    # A frozen picture still changes the statistics text: about 2,000 pixels.
    changed = sum(1 for p in diff.get_flattened_data() if max(p) > 24)
    print(f"{name}: {'moving' if changed > 20000 else 'FROZEN'} ({changed} pixels changed)")
PY2
fi
if [ "$run" = unplug ] && [ -s "$out/received.flv" ]; then
  # The stream went on while the device was away: one frame from then.
  ffmpeg -hide_banner -loglevel error -y -ss 8 -i "$out/received.flv" -frames:v 1 "$out/frame-from-stream.png"
fi
for t in "$out"/title*.txt "$out"/box-*.txt; do
  [ -e "$t" ] && echo "$(basename "$t"): $(cat "$t")"
done
echo "--- files"
if [ "$run" = stream ]; then
  echo "--- bitrates the stream was started with: $(grep -o -- '-b:v [0-9]*k' "$out/app.log" | tr '\n' ' ')"
fi
for f in "$out"/rec/* "$out"/received.flv "$out"/received-2.flv; do
  [ -e "$f" ] && probe "$f"
done
exit 0
