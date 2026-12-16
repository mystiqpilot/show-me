#!/bin/bash
# Builds the release files into dist/:
#
#   show-me-<version>-linux-x86_64.tar.gz     program, ONNX Runtime, menu entry and icon,
#                                             README, licences
#   show-me-<version>-x86_64.AppImage         Linux program with its own ffmpeg and ONNX
#                                             Runtime, one file
#   show-me-<version>-x86_64.AppImage.zsync   update data for AppImageUpdate and the like
#   show-me-<version>-windows-x86_64.zip      portable Windows folder: ffmpeg.exe, and ONNX
#                                             Runtime with the Visual C++ runtime in its
#                                             own onnxruntime folder
#   show-me-<version>-windows-x86_64-winget.zip   the same without ffmpeg.exe and the Visual
#                                             C++ runtime and without a top folder, for
#                                             winget (which installs both)
#   show-me-<version>-android.apk             arm64-v8a and x86_64, ffmpeg and ONNX Runtime
#                                             included
#   SHA256SUMS.txt
#   winget/manifests/m/mystiqpilot/show-me/<version>/   winget manifests for the winget zip,
#                                             filled from packaging/winget/ (not uploaded)
#   release-notes.md                          the release page's start: the download
#                                             table in English and Ukrainian (not uploaded)
#
#   tools/release.sh
#
# Needs what the normal builds need (see README), plus zig and cargo-zigbuild
# on the PATH for Linux and Windows, android/ffmpeg/build.sh,
# tools/ffmpeg-windows.sh and tools/ffmpeg-linux.sh run before, and for the
# AppImage: appimagetool (APPIMAGETOOL, default appimagetool-x86_64.AppImage or
# appimagetool on the PATH), the AppImage type 2 runtime it embeds
# (APPIMAGE_RUNTIME, default runtime-x86_64 next to appimagetool; pinned so the
# build does not fetch the newest one) and zsyncmake. PyYAML and jsonschema let
# it check the winget manifests (packaging/winget/check.py). ONNX Runtime and
# the Visual C++ runtime are fetched by tools/onnxruntime.sh (curl, 7z), each
# download checked against its pinned hash.
#
# The APK is signed with Show Me's own key: SHOWME_KEYSTORE names the PKCS12
# file and SHOWME_KEYSTORE_PASSWORD its password. The script stops when the
# APK's certificate is not the one in packaging/android-signing-cert.sha256,
# unless SHOWME_DEBUG_SIGNED=1 (a test build signed with the debug key).
# .github/workflows/release.yml runs this script on GitHub for every tag.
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
# Only Gradle gets the key's password, not the compilers and build scripts.
keystore_password="${SHOWME_KEYSTORE_PASSWORD:-}"
unset SHOWME_KEYSTORE_PASSWORD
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

# What the AppImage and the Windows zip take from earlier builds, checked
# before the long compiles.
windows_ffmpeg="$root/target/ffmpeg-win/ffmpeg.exe"
[ -f "$windows_ffmpeg" ] || fail "no ffmpeg.exe: run /projects/show-me/tools/ffmpeg-windows.sh"
linux_ffmpeg="$root/target/ffmpeg-linux/ffmpeg"
[ -f "$linux_ffmpeg" ] || fail "no Linux ffmpeg: run /projects/show-me/tools/ffmpeg-linux.sh"
appimagetool="${APPIMAGETOOL:-$(command -v appimagetool-x86_64.AppImage || command -v appimagetool || true)}"
[ -n "$appimagetool" ] && [ -x "$appimagetool" ] || fail "no appimagetool (set APPIMAGETOOL)"
appimage_runtime="${APPIMAGE_RUNTIME:-$(dirname "$appimagetool")/runtime-x86_64}"
[ -f "$appimage_runtime" ] || fail "no AppImage runtime at $appimage_runtime (set APPIMAGE_RUNTIME)"
command -v zsyncmake >/dev/null || fail "no zsyncmake (package zsync): the AppImage needs its .zsync file"
# ONNX Runtime for object detection goes into every package, so that each
# works as it is unpacked; the portable Windows zip also carries the Visual
# C++ runtime it needs (winget installs that as a dependency instead).
tools/onnxruntime.sh linux windows vcruntime android >/dev/null || fail "ONNX Runtime (tools/onnxruntime.sh)"
ort_linux="$root/target/release/libonnxruntime.so.1"
ort_windows="$root/target/x86_64-pc-windows-gnu/release/onnxruntime"
vc_dlls="vcruntime140.dll vcruntime140_1.dll msvcp140.dll msvcp140_1.dll"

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

echo "== Android"
for abi in arm64-v8a x86_64; do
  [ -f "$root/android/app/src/main/jniLibs/$abi/libffmpeg.so" ] || fail "no ffmpeg for $abi: run android/ffmpeg/build.sh"
done
cargo ndk -t arm64-v8a -t x86_64 -P 26 -o "$root/android/app/src/main/jniLibs" build --release --lib || fail "Android library"
[ -f "$root/android/local.properties" ] || echo "sdk.dir=$ANDROID_HOME" > "$root/android/local.properties"
(cd "$root/android" && SHOWME_KEYSTORE_PASSWORD="$keystore_password" ./gradlew --quiet assembleRelease) || fail "APK"
apk="$root/android/app/build/outputs/apk/release/app-release.apk"
# A phone installs an update only when it is signed with the same key.
build_tools="$(ls -d "$ANDROID_HOME"/build-tools/* 2>/dev/null | sort -V | tail -1)"
[ -x "$build_tools/apksigner" ] || fail "no apksigner in $ANDROID_HOME/build-tools"
signers="$("$build_tools/apksigner" verify --print-certs "$apk")" || fail "apksigner cannot verify the APK"
apk_cert="$(printf '%s\n' "$signers" | grep -i -m1 'certificate SHA-256 digest' | sed 's/.*: *//' | tr -d ' ')"
if [ "$apk_cert" != "$(tr -d ' \n' < packaging/android-signing-cert.sha256)" ]; then
  printf '%s\n' "$signers" >&2
  [ "${SHOWME_DEBUG_SIGNED:-}" = 1 ] ||
    fail "the APK is not signed with Show Me's key (SHOWME_KEYSTORE; SHOWME_DEBUG_SIGNED=1 for a test build)"
  echo "release: the APK is signed with another key, $apk_cert: a test build only" >&2
fi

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
    "| FFmpeg n8.1.3, as a separate program in the Android APK and in the Linux AppImage, and as ffmpeg.exe in the portable Windows zip | GPL-3.0-or-later as configured | https://ffmpeg.org |",
    "| x264, stable branch at b35605ace3ddf7c1a5d67a2eb553f034aef41d55 (inside all three FFmpeg builds) | GPL-2.0-or-later | https://code.videolan.org/videolan/x264 |",
    "| Mbed TLS 3.6.8 (inside the Android FFmpeg and the AppImage's FFmpeg) | Apache-2.0 | https://github.com/Mbed-TLS/mbedtls |",
    "| nv-codec-headers n12.1.14.0 (inside ffmpeg.exe and the AppImage's FFmpeg) | MIT | https://github.com/FFmpeg/nv-codec-headers |",
    "| AMF headers v1.5.3 (inside ffmpeg.exe and the AppImage's FFmpeg) | MIT | https://github.com/GPUOpen-LibrariesAndSDKs/AMF |",
    "| ONNX Runtime 1.32.0, Microsoft's official build, for object detection: libonnxruntime.so.1 in the AppImage and the .tar.gz, onnxruntime\\onnxruntime.dll in both Windows zips, libonnxruntime.so in the APK | MIT, see ONNXRuntime-LICENSE.txt; the parts inside it are in ONNXRuntime-ThirdPartyNotices.txt | https://github.com/microsoft/onnxruntime |",
    "| Microsoft Visual C++ runtime 14.52.37029.0 (vcruntime140.dll, vcruntime140_1.dll, msvcp140.dll, msvcp140_1.dll), unchanged from Microsoft's redistributable, in the portable Windows zip's onnxruntime folder, loaded only for object detection | Microsoft Visual C++ Redistributable licence terms | https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist |",
    "| AppImage type 2 runtime, release 20251108 (the start of the AppImage file), statically linked with libfuse 3.15.0, squashfuse 0.5.2, zstd, zlib, mimalloc and musl | MIT; libfuse LGPL-2.1-only, squashfuse BSD-2-Clause, zstd BSD-3-Clause, zlib Zlib, mimalloc MIT, musl MIT | https://github.com/AppImage/type2-runtime |",
    "",
    "The scripts that build all of the above are in the Show Me repository at the tag of this",
    "release (https://github.com/mystiqpilot/show-me): android/ffmpeg/build.sh fetches FFmpeg",
    "(tag n8.1.3 of https://github.com/FFmpeg/FFmpeg), x264 (the commit above) and Mbed TLS",
    "(tag mbedtls-3.6.8); tools/ffmpeg-windows.sh builds ffmpeg.exe from the same FFmpeg and x264",
    "sources with the two header packages above, and tools/ffmpeg-linux.sh builds the AppImage's",
    "FFmpeg from the same FFmpeg, x264 and Mbed TLS sources with the same header packages. Those",
    "sources, unchanged, are the corresponding source of the FFmpeg programs shipped here. The",
    "winget zip carries no FFmpeg and no Visual C++ runtime: winget installs its ffmpeg package",
    "(Gyan.FFmpeg) and Microsoft.VCRedist.2015+.x64 with it.",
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
cp target/onnxruntime/ONNXRuntime-LICENSE.txt target/onnxruntime/ONNXRuntime-ThirdPartyNotices.txt "$stage/"
cp "$stage/THIRD-PARTY.md" "$dist/THIRD-PARTY.md"

cp "$linux_bin" "$stage/show-me"
cp "$ort_linux" "$stage/libonnxruntime.so.1"
# The desktop entry and its icon: Wayland desktops show a window's icon only
# through an installed entry (README, "Linux menu entry").
cp assets/linux/show-me.desktop "$stage/show-me.desktop"
cp assets/icon/show-me-256.png "$stage/show-me.png"
(cd "$dist/stage" && tar --owner=0 --group=0 --numeric-owner -czf "$dist/$name-linux-x86_64.tar.gz" "$name") || fail "tar"
rm "$stage/show-me" "$stage/libonnxruntime.so.1" "$stage/show-me.desktop" "$stage/show-me.png"

echo "== AppImage"
# The program needs only glibc; everything else it loads from the system at
# run time (Wayland, X11, EGL, Vulkan), which an AppImage must not bundle. Its
# own ffmpeg sits next to it in usr/bin, where the app looks first, and ONNX
# Runtime (which needs only glibc and libstdc++) in usr/lib/show-me.
appdir="$dist/stage/AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/lib/show-me" "$appdir/usr/share/applications" \
  "$appdir/usr/share/icons/hicolor/256x256/apps" "$appdir/usr/share/doc/show-me"
cp "$linux_bin" "$appdir/usr/bin/show-me"
cp "$linux_ffmpeg" "$appdir/usr/bin/ffmpeg"
cp "$ort_linux" "$appdir/usr/lib/show-me/libonnxruntime.so.1"
cp assets/linux/show-me.desktop "$appdir/usr/share/applications/show-me.desktop"
cp assets/icon/show-me-256.png "$appdir/usr/share/icons/hicolor/256x256/apps/show-me.png"
cp "$stage"/* "$appdir/usr/share/doc/show-me/"
ln -s usr/bin/show-me "$appdir/AppRun"
ln -s usr/share/applications/show-me.desktop "$appdir/show-me.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/show-me.png "$appdir/show-me.png"
ln -s show-me.png "$appdir/.DirIcon"
appimage="$name-x86_64.AppImage"
# Update information: AppImageUpdate and the like fetch the .zsync file of the
# latest GitHub release, uploaded next to the AppImage.
update_info="gh-releases-zsync|mystiqpilot|show-me|latest|show-me-*-x86_64.AppImage.zsync"
(cd "$dist" && ARCH=x86_64 VERSION="$version" APPIMAGE_EXTRACT_AND_RUN=1 \
  "$appimagetool" --no-appstream --runtime-file "$appimage_runtime" -u "$update_info" \
  "$appdir" "$appimage") || fail "AppImage"
[ -f "$dist/$appimage.zsync" ] || fail "no $appimage.zsync next to the AppImage"

echo "== Windows zips"
# Portable: a folder with everything (ffmpeg.exe beside the program, ONNX
# Runtime with the Visual C++ runtime it needs in an onnxruntime folder, so
# that those DLLs never stand in for the system's in the program or in
# ffmpeg.exe and load only for detection), unpack and run.
cp "$windows_bin" "$stage/show-me.exe"
mkdir -p "$stage/onnxruntime"
cp "$ort_windows/onnxruntime.dll" "$stage/onnxruntime/onnxruntime.dll"
cp "$windows_ffmpeg" "$stage/ffmpeg.exe"
for dll in $vc_dlls; do cp "$ort_windows/$dll" "$stage/onnxruntime/$dll"; done
(cd "$dist/stage" && zip -q -r -X "$dist/$name-windows-x86_64.zip" "$name") || fail "zip"
rm "$stage/ffmpeg.exe"
for dll in $vc_dlls; do rm "$stage/onnxruntime/$dll"; done
# winget: no ffmpeg.exe and no Visual C++ runtime (the manifest makes winget
# install both with it) and no top folder, so the manifest's path to
# show-me.exe stays the same.
winget_zip="$name-windows-x86_64-winget.zip"
(cd "$stage" && zip -q -r -X "$dist/$winget_zip" .) || fail "winget zip"
rm -r "$stage/show-me.exe" "$stage/onnxruntime"

echo "== winget manifests"
winget_dir="$dist/winget/manifests/m/mystiqpilot/show-me/$version"
mkdir -p "$winget_dir"
winget_sha="$(sha256sum "$dist/$winget_zip" | cut -d' ' -f1 | tr a-f A-F)"
winget_url="https://github.com/mystiqpilot/show-me/releases/download/v$version/$winget_zip"
for manifest in packaging/winget/*.yaml; do
  sed -e "s|{{VERSION}}|$version|g" -e "s|{{INSTALLER_URL}}|$winget_url|g" \
    -e "s|{{INSTALLER_SHA256}}|$winget_sha|g" "$manifest" > "$winget_dir/$(basename "$manifest")"
done
if python3 -c 'import jsonschema, yaml' 2>/dev/null; then
  python3 packaging/winget/check.py "$winget_dir" --installer "$dist/$winget_zip" || fail "winget manifests"
else
  echo "release: PyYAML and jsonschema missing, winget manifests not checked" >&2
fi

cp "$apk" "$dist/$name-android.apk"
rm -rf "$dist/stage"

echo "== No builder paths in the release files"
check="$dist/.check"
mkdir -p "$check"
tar -xzf "$dist/$name-linux-x86_64.tar.gz" -C "$check"
unzip -q -o "$dist/$name-windows-x86_64.zip" -d "$check/win"
unzip -q -o "$dist/$winget_zip" -d "$check/winget"
unzip -q -o "$dist/$name-android.apk" -d "$check/apk"
(cd "$check" && "$dist/$appimage" --appimage-extract >/dev/null) || fail "cannot unpack the AppImage"
# Each package carries what it needs at run time.
for need in "$name/show-me" "$name/libonnxruntime.so.1" \
  squashfs-root/usr/bin/show-me squashfs-root/usr/bin/ffmpeg squashfs-root/usr/lib/show-me/libonnxruntime.so.1 \
  "win/$name/show-me.exe" "win/$name/ffmpeg.exe" "win/$name/onnxruntime/onnxruntime.dll" \
  $(for dll in $vc_dlls; do echo "win/$name/onnxruntime/$dll"; done) \
  winget/show-me.exe winget/onnxruntime/onnxruntime.dll \
  apk/lib/arm64-v8a/libonnxruntime.so apk/lib/x86_64/libonnxruntime.so apk/lib/arm64-v8a/libffmpeg.so; do
  [ -s "$check/$need" ] || fail "$need is missing from its package"
done
# Nothing of ONNX Runtime or the C++ runtime beside show-me.exe and ffmpeg.exe.
for dir in "win/$name" winget; do
  for dll in onnxruntime.dll $vc_dlls; do
    [ ! -e "$check/$dir/$dll" ] || fail "$dir/$dll must be in the onnxruntime folder, not beside the program"
  done
done
cp -r "$dist/winget" "$check/winget-manifests"
# The archives' own lists too (owner names, paths).
tar -tvzf "$dist/$name-linux-x86_64.tar.gz" > "$check/tar-list.txt"
unzip -Z "$dist/$name-windows-x86_64.zip" > "$check/zip-list.txt"
unzip -Z "$dist/$winget_zip" > "$check/winget-zip-list.txt"
unsquashfs -o "$("$dist/$appimage" --appimage-offset)" -lln "$dist/$appimage" > "$check/appimage-list.txt" 2>/dev/null ||
  fail "cannot list the AppImage"
# Files in the AppImage belong to root, not to the builder's numeric user.
if awk 'NR > 1 && $2 !~ /^0\/0$/ { found = 1 } END { exit !found }' "$check/appimage-list.txt"; then
  fail "AppImage files are not owned by 0/0 (see unsquashfs -lln)"
fi
# GitHub's runners build as a generic account, not a person: there only its
# home folder is looked for.
leak_name="$user"
[ "${GITHUB_ACTIONS:-}" = true ] && leak_name="$HOME"
if grep -r -a -l -i -e "$HOME" -e "$leak_name" "$check" > "$dist/.leaks" 2>/dev/null && [ -s "$dist/.leaks" ]; then
  echo "builder paths found in:" >&2
  sed "s|$check/||" "$dist/.leaks" >&2
  rm -rf "$check"
  fail "clean the paths before publishing (for libffmpeg.so: rebuild it from a neutral path)"
fi
rm -rf "$check" "$dist/.leaks"

(cd "$dist" && sha256sum "$name"-* > SHA256SUMS.txt)
# The release page's start, from packaging/release-notes.md.
sed "s|{{VERSION}}|$version|g" packaging/release-notes.md > "$dist/release-notes.md"
# winget updates are submitted by a community automation (Dumplings, task
# mystiqpilot.show-me) that reads the published release: it takes the asset
# ending in -windows-x86_64-winget.zip and splits the notes at a heading that
# reads exactly "Українською". Both must stay as they are.
grep -qx '## Українською' "$dist/release-notes.md" ||
  fail "release-notes.md lost its '## Українською' heading, which winget's automation splits the notes at"
[ -s "$dist/$name-windows-x86_64-winget.zip" ] ||
  fail "the winget zip must be named $name-windows-x86_64-winget.zip for winget's automation"
ls -l "$dist"
