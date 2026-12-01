#!/bin/bash
# Builds the release files into dist/:
#
#   show-me-<version>-linux-x86_64.tar.gz     program, menu entry and icon, README, licences
#   show-me-<version>-windows-x86_64.zip      the same for Windows
#   show-me-<version>-android.apk             arm64-v8a and x86_64
#   SHA256SUMS.txt
#
#   tools/release.sh
#
# Needs what the normal builds need (see README), plus zig and cargo-zigbuild
# on the PATH for Linux and Windows, and android/ffmpeg/build.sh run before.
#
# The builder's own folders are kept out of the binaries: Rust and C paths are
# rewritten to neutral ones, and the script stops if a release file still
# contains the home folder's path. The bundled ffmpeg prints its configure
# line, so build it from a path without personal names (android/ffmpeg/build.sh
# through such a path, with NDK= pointing at the NDK the same way).
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root" || exit 1
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
name="show-me-$version"
dist="$root/dist"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.2.12479018}"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"

# A build folder of its own: these flags differ from a normal build's and
# would otherwise make both rebuild everything each time.
export CARGO_TARGET_DIR="$root/target/dist-build"
export RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$root=/show-me --remap-path-prefix=$HOME=/builder"
export CFLAGS="-ffile-prefix-map=$cargo_home=/cargo -ffile-prefix-map=$root=/show-me -ffile-prefix-map=$HOME=/builder"

fail() { echo "release: $*" >&2; exit 1; }

echo "== Linux x86_64 (glibc 2.31 and newer)"
cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.31 || fail "Linux build"
linux_bin="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/show-me"

echo "== Windows x86_64"
cargo zigbuild --release --target x86_64-pc-windows-gnu || fail "Windows build"
windows_bin="$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/show-me.exe"

echo "== Android"
for abi in arm64-v8a x86_64; do
  [ -f "$root/android/app/src/main/jniLibs/$abi/libffmpeg.so" ] || fail "no ffmpeg for $abi: run android/ffmpeg/build.sh"
done
cargo ndk -t arm64-v8a -t x86_64 -P 26 -o "$root/android/app/src/main/jniLibs" build --release --lib || fail "Android library"
[ -f "$root/android/local.properties" ] || echo "sdk.dir=$ANDROID_HOME" > "$root/android/local.properties"
(cd "$root/android" && ./gradlew --quiet assembleRelease) || fail "APK"
apk="$root/android/app/build/outputs/apk/release/app-release.apk"

echo "== Third-party list"
rm -rf "$dist"
stage="$dist/stage/$name"
mkdir -p "$stage"
python3 - "$stage/THIRD-PARTY.md" <<'PY' || fail "third-party list"
import json, subprocess, sys
seen = {}
for target in ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-gnu", "aarch64-linux-android"):
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", target],
        capture_output=True, text=True, check=True).stdout)
    # Only what the build really uses on that platform.
    used = {node["id"] for node in meta["resolve"]["nodes"]}
    for package in meta["packages"]:
        if package["id"] in used and package["name"] != "show-me":
            seen[(package["name"], package["version"])] = (
                package.get("license") or "see its repository", package.get("repository") or "")
lines = [
    "# Third-party software in Show Me",
    "",
    "Show Me itself is licensed under GPL-3.0-or-later (see LICENSE). It is built from the",
    "following parts, each under its own licence.",
    "",
    "## Parts that are not Rust crates",
    "",
    "| Part | Licence | Where |",
    "|---|---|---|",
    "| Fira Sans ExtraBold 4.301 (overlay font) | SIL OFL 1.1, see OFL.txt | https://github.com/mozilla/Fira |",
    "| egui's built-in fonts: Ubuntu Light, Hack, Noto Emoji, emoji-icon-font | Ubuntu Font Licence 1.0, MIT, SIL OFL 1.1, MIT | https://github.com/emilk/egui |",
    "| libuvc 0.0.7 (Android) | BSD-3-Clause | https://github.com/libuvc/libuvc |",
    "| libusb (Android) | LGPL-2.1-or-later | https://github.com/libusb/libusb |",
    "| FFmpeg n8.1.3, as a separate program in the Android APK | GPL-3.0-or-later as configured | https://ffmpeg.org |",
    "| x264 (inside that FFmpeg) | GPL-2.0-or-later | https://code.videolan.org/videolan/x264 |",
    "| Mbed TLS 3.6.8 (inside that FFmpeg) | Apache-2.0 | https://github.com/Mbed-TLS/mbedtls |",
    "",
    "The source of everything above, and the scripts that build it, are in the Show Me",
    "repository at the tag of this release: https://github.com/mystiqpilot/show-me",
    "",
    "## Rust crates",
    "",
    "| Crate | Version | Licence | Repository |",
    "|---|---|---|---|",
]
for (crate, version), (licence, repository) in sorted(seen.items()):
    lines.append(f"| {crate} | {version} | {licence} | {repository} |")
open(sys.argv[1], "w", encoding="utf-8").write("\n".join(lines) + "\n")
print(len(seen), "crates listed")
PY

echo "== Packages"
cp README.md LICENSE "$stage/"
cp assets/fonts/OFL.txt "$stage/OFL.txt"
cp "$stage/THIRD-PARTY.md" "$dist/THIRD-PARTY.md"

cp "$linux_bin" "$stage/show-me"
# The desktop entry and its icon: Wayland desktops show a window's icon only
# through an installed entry (README, "Linux menu entry").
cp assets/linux/show-me.desktop "$stage/show-me.desktop"
cp assets/icon/show-me-256.png "$stage/show-me.png"
(cd "$dist/stage" && tar --owner=0 --group=0 --numeric-owner -czf "$dist/$name-linux-x86_64.tar.gz" "$name") || fail "tar"
rm "$stage/show-me" "$stage/show-me.desktop" "$stage/show-me.png"

cp "$windows_bin" "$stage/show-me.exe"
(cd "$dist/stage" && zip -q -r -X "$dist/$name-windows-x86_64.zip" "$name") || fail "zip"

cp "$apk" "$dist/$name-android.apk"
rm -rf "$dist/stage"

echo "== No builder paths in the release files"
check="$dist/.check"
mkdir -p "$check"
tar -xzf "$dist/$name-linux-x86_64.tar.gz" -C "$check"
unzip -q -o "$dist/$name-windows-x86_64.zip" -d "$check/win"
unzip -q -o "$dist/$name-android.apk" -d "$check/apk"
user="$(basename "$HOME")"
if grep -r -a -l -i -e "$HOME" -e "/home/$user" -e "$user/" "$check" > "$dist/.leaks" 2>/dev/null && [ -s "$dist/.leaks" ]; then
  echo "builder paths found in:" >&2
  sed "s|$check/||" "$dist/.leaks" >&2
  rm -rf "$check"
  fail "clean the paths before publishing (for libffmpeg.so: rebuild it from a neutral path)"
fi
rm -rf "$check" "$dist/.leaks"

(cd "$dist" && sha256sum "$name"-* > SHA256SUMS.txt)
ls -l "$dist"
