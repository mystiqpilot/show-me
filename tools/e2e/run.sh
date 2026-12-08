#!/bin/bash
# End-to-end runs of the release binary against the built-in test source, in
# a hidden nested KWin session: nothing appears on the desktop, no sound.
#
#   tools/e2e/run.sh signal|manual|chunks|mjpeg|original|stream|overlay|shader|look|burnin
#
# Results land in target/e2e/<run>/: app.log, screenshots, rec/.
# SHOWME_E2E_ENCODER=auto lets the app pick a hardware encoder (default x264).
# SHOWME_E2E_BIN=<program> tests another build than target/release/show-me.
run="${1:?run name}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/target/e2e/$run"
src="$root/target/e2e-src"
bin="${SHOWME_E2E_BIN:-$root/target/release/show-me}"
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

source=pattern; fps=30; script='live:600'; xw="--xwayland"; limit=60; extra=""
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
  *) echo "unknown run"; exit 2 ;;
esac
printf '%s\nshow_stats = true\nrecord_dir = "%s"\nencoder = "%s"\n%s\n' \
  "$cfg" "$out/rec" "${SHOWME_E2E_ENCODER:-x264}" "$extra" > "$out/config.toml"

cat > "$out/session.sh" <<SESSION
#!/bin/bash
cd "$out"
export SHOWME_CONFIG="$out/config.toml" SHOWME_TEST_SOURCE="$source" SHOWME_TEST_FPS=$fps SHOWME_TEST_SCRIPT="$script" SHOWME_LOG=debug
shot() { QT_QPA_PLATFORM=wayland spectacle -b -n -f -o "$out/\$1.png" >/dev/null 2>&1; }
x() { python3 "$root/tools/e2e/xdrive.py" "\$@"; }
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
    x click 0.354 0.754; sleep 1.5; shot settings   # "Overlay settings…"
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
    x click 0.62 0.668; sleep 1.5; shot picture-dialog   # "Brightness and contrast…"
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
esac
true
SESSION
chmod +x "$out/session.sh"

unit="showme-e2e-$run-$$"
systemd-run --user --scope -q --unit="$unit" -p MemoryMax=4G -p MemorySwapMax=0 \
  timeout "$limit" env XDG_CONFIG_HOME="$out/xdg/config" XDG_DATA_HOME="$out/xdg/data" \
  XDG_CACHE_HOME="$out/xdg/cache" PULSE_SERVER=none PIPEWIRE_REMOTE=none \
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
echo "--- files"
if [ "$run" = stream ]; then
  echo "--- bitrates the stream was started with: $(grep -o -- '-b:v [0-9]*k' "$out/app.log" | tr '\n' ' ')"
fi
for f in "$out"/rec/* "$out"/received.flv "$out"/received-2.flv; do
  [ -e "$f" ] && probe "$f"
done
exit 0
