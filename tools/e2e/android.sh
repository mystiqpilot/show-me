#!/bin/bash
# End-to-end run of the Android build on a booted emulator or phone.
#
#   tools/e2e/android.sh [adb-serial]        # default: emulator-5596
#
# Installs the debug APK (android/build.sh makes it), then plays the "one file
# per flight" scenario against the built-in test source: 8 s of picture, 8 s
# of snow, picture again, and finally a hard stop of the app. Expected: a
# complete MP4 of about 10 s (8 s + the 3 s grace set here) and a second file
# left as a playable MKV. Results land in target/e2e/android/.
#
# An emulator that works for this (API 35, x86_64, software GPU):
#   emulator -avd <name> -port 5596 -no-window -no-audio -no-snapshot -gpu swiftshader_indirect
root="$(cd "$(dirname "$0")/../.." && pwd)"
serial="${1:-emulator-5596}"
adb="${ANDROID_HOME:-$HOME/Android/Sdk}/platform-tools/adb -s $serial"
apk="$root/android/app/build/outputs/apk/debug/app-debug.apk"
out="$root/target/e2e/android"
pkg=tools.apachi.showme
mkdir -p "$out"

[ -f "$apk" ] || { echo "no APK: run android/build.sh first" >&2; exit 1; }
$adb get-state >/dev/null 2>&1 || { echo "device $serial is not connected" >&2; exit 1; }

$adb shell am force-stop $pkg
$adb install -r "$apk" | tail -1
$adb shell pm grant $pkg android.permission.CAMERA
$adb shell 'rm -rf /sdcard/Movies/FPV'
printf 'auto_record = "signal"\nsignal_grace_s = 3.0\nshow_stats = true\n\n[overlay]\ntext = "Тест 07"\n' |
  $adb shell "run-as $pkg sh -c 'mkdir -p files && cat > files/config.toml'"

$adb logcat -c
$adb shell am start -n $pkg/.MainActivity \
  --es SHOWME_TEST_SOURCE pattern --es SHOWME_TEST_SCRIPT "live:8,snow:8,live:600" --es SHOWME_LOG debug >/dev/null
$adb shell 'sleep 6'
$adb exec-out screencap -p > "$out/signal-live.png"     # first flight is being recorded
$adb shell 'sleep 8'
$adb exec-out screencap -p > "$out/signal-lost.png"     # snow: the first file is closed
$adb shell 'sleep 7'
$adb shell am force-stop $pkg                           # hard stop during the second flight
$adb shell 'sleep 2'

echo "--- app log"
$adb logcat -d -s showme:V System.err:W AndroidRuntime:E 2>&1 |
  grep -vE "ffmpeg: (frame|$)|beginning of" |
  sed 's|/data/app/[^ ]*/lib/[a-z0-9_-]*/||; s|-hide_banner.*FPV/|… |; s/^[0-9-]* //' | tail -12

echo "--- files"
find "$out" -maxdepth 1 \( -name 'FPV_*.mp4' -o -name 'FPV_*.mkv' \) -delete
for name in $($adb shell ls /sdcard/Movies/FPV/ 2>/dev/null | tr -d '\r'); do
  $adb pull "/sdcard/Movies/FPV/$name" "$out/" >/dev/null 2>&1
  printf '%s  ' "$name"
  ffprobe -v error -count_frames \
    -show_entries stream=codec_name,width,height,r_frame_rate,nb_read_frames:format=duration \
    -of csv=p=0 "$out/$name" 2>&1 | tr '\n' ' '
  echo
done
