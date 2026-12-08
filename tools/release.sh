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
# The builder's name never reaches the release files. Run the script from a
# checkout whose path has no user name in it (another mount or a copy outside
# the home folder; it refuses otherwise). The crates, zig's cache and the
# Android SDK are then reached through folders inside the build folder too, so
# every path a compiler sees is neutral; Rust and C paths are still rewritten,
# and the script stops if any release file contains the user name or the home
# folder. The bundled ffmpeg programs print their configure line: build them
# through the same kind of path (android/ffmpeg/build.sh with NDK= pointing at
# the NDK through it, tools/ffmpeg-windows.sh).
fail() { echo "release: $*" >&2; exit 1; }
root="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$root" || exit 1
user="$(id -un)"
case "$root" in
  "$HOME"*|*"$user"*) fail "$root names the user: run this from a checkout outside the home folder" ;;
esac
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
name="show-me-$version"
dist="$root/dist"
neutral="$root/target/release-env"
mkdir -p "$neutral/cache" || fail "no build folder"
sdk="${ANDROID_HOME:-$HOME/Android/Sdk}"
ndk="${ANDROID_NDK_HOME:-$sdk/ndk/27.2.12479018}"
ln -sfn "$sdk" "$neutral/android-sdk"
ln -sfn "$ndk" "$neutral/android-ndk"
export ANDROID_HOME="$neutral/android-sdk" ANDROID_NDK_HOME="$neutral/android-ndk"
# Crates fetched again into the build folder, so their paths are neutral.
export CARGO_HOME="$neutral/cargo"
cargo_home="$CARGO_HOME"
# zig's and cargo-zigbuild's caches (zig compiles the C runtime pieces there).
export XDG_CACHE_HOME="$neutral/cache" ZIG_GLOBAL_CACHE_DIR="$neutral/cache/zig" ZIG_LOCAL_CACHE_DIR="$neutral/cache/zig-local"
# The Windows icon and version resource need a resource compiler; the NDK's
# llvm-windres does it when no MinGW one is installed.
ndk_windres="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-windres"
[ -z "${SHOWME_WINDRES:-}" ] && [ -x "$ndk_windres" ] && export SHOWME_WINDRES="$ndk_windres"

# A build folder of its own: these flags differ from a normal build's and
# would otherwise make both rebuild everything each time.
export CARGO_TARGET_DIR="$neutral/build"
export RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$root=/show-me --remap-path-prefix=$HOME=/builder"
export CFLAGS="-ffile-prefix-map=$cargo_home=/cargo -ffile-prefix-map=$root=/show-me -ffile-prefix-map=$HOME=/builder"

echo "== Linux x86_64 (glibc 2.31 and newer)"
cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.31 || fail "Linux build"
linux_bin="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/show-me"

echo "== Windows x86_64"
cargo zigbuild --release --target x86_64-pc-windows-gnu || fail "Windows build"
windows_bin="$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/show-me.exe"
# ffmpeg.exe for the zip, built through the neutral path (its configure line
# stays inside the program): /projects/show-me/tools/ffmpeg-windows.sh
windows_ffmpeg="$root/target/ffmpeg-win/ffmpeg.exe"
[ -f "$windows_ffmpeg" ] || fail "no ffmpeg.exe: run /projects/show-me/tools/ffmpeg-windows.sh"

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
    "| Phosphor Icons 2.1, regular (menu icons, cut down to the ones used) | MIT, see Phosphor-LICENSE.txt | https://github.com/phosphor-icons/core |",
    "| libuvc 0.0.7 (Android) | BSD-3-Clause | https://github.com/libuvc/libuvc |",
    "| libusb (Android) | LGPL-2.1-or-later | https://github.com/libusb/libusb |",
    "| FFmpeg n8.1.3, as a separate program in the Android APK and as ffmpeg.exe in the Windows zip | GPL-3.0-or-later as configured | https://ffmpeg.org |",
    "| x264, stable branch at b35605ace3ddf7c1a5d67a2eb553f034aef41d55 (inside both FFmpeg builds) | GPL-2.0-or-later | https://code.videolan.org/videolan/x264 |",
    "| Mbed TLS 3.6.8 (inside the Android FFmpeg) | Apache-2.0 | https://github.com/Mbed-TLS/mbedtls |",
    "| nv-codec-headers n12.1.14.0 (inside ffmpeg.exe) | MIT | https://github.com/FFmpeg/nv-codec-headers |",
    "| AMF headers v1.5.3 (inside ffmpeg.exe) | MIT | https://github.com/GPUOpen-LibrariesAndSDKs/AMF |",
    "",
    "The scripts that build all of the above are in the Show Me repository at the tag of this",
    "release (https://github.com/mystiqpilot/show-me): android/ffmpeg/build.sh fetches FFmpeg",
    "(tag n8.1.3 of https://github.com/FFmpeg/FFmpeg), x264 (the commit above) and Mbed TLS",
    "(tag mbedtls-3.6.8), and tools/ffmpeg-windows.sh builds ffmpeg.exe from the same FFmpeg and x264",
    "sources with the two header packages above. Those sources, unchanged, are the",
    "corresponding source of the FFmpeg programs shipped here.",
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
cp assets/fonts/Phosphor-LICENSE.txt "$stage/Phosphor-LICENSE.txt"
cp "$stage/THIRD-PARTY.md" "$dist/THIRD-PARTY.md"

cp "$linux_bin" "$stage/show-me"
# The desktop entry and its icon: Wayland desktops show a window's icon only
# through an installed entry (README, "Linux menu entry").
cp assets/linux/show-me.desktop "$stage/show-me.desktop"
cp assets/icon/show-me-256.png "$stage/show-me.png"
(cd "$dist/stage" && tar --owner=0 --group=0 --numeric-owner -czf "$dist/$name-linux-x86_64.tar.gz" "$name") || fail "tar"
rm "$stage/show-me" "$stage/show-me.desktop" "$stage/show-me.png"

cp "$windows_bin" "$stage/show-me.exe"
cp "$windows_ffmpeg" "$stage/ffmpeg.exe"
(cd "$dist/stage" && zip -q -r -X "$dist/$name-windows-x86_64.zip" "$name") || fail "zip"
rm "$stage/ffmpeg.exe"

cp "$apk" "$dist/$name-android.apk"
rm -rf "$dist/stage"

echo "== No builder paths in the release files"
check="$dist/.check"
mkdir -p "$check"
tar -xzf "$dist/$name-linux-x86_64.tar.gz" -C "$check"
unzip -q -o "$dist/$name-windows-x86_64.zip" -d "$check/win"
unzip -q -o "$dist/$name-android.apk" -d "$check/apk"
# The archives' own lists too (owner names, paths).
tar -tvzf "$dist/$name-linux-x86_64.tar.gz" > "$check/tar-list.txt"
unzip -Z "$dist/$name-windows-x86_64.zip" > "$check/zip-list.txt"
if grep -r -a -l -i -e "$HOME" -e "$user" "$check" > "$dist/.leaks" 2>/dev/null && [ -s "$dist/.leaks" ]; then
  echo "builder paths found in:" >&2
  sed "s|$check/||" "$dist/.leaks" >&2
  rm -rf "$check"
  fail "clean the paths before publishing (for libffmpeg.so: rebuild it from a neutral path)"
fi
rm -rf "$check" "$dist/.leaks"

(cd "$dist" && sha256sum "$name"-* > SHA256SUMS.txt)
ls -l "$dist"
