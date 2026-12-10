#!/usr/bin/env bash
# Fetches ONNX Runtime (MIT, Microsoft's official builds) for object
# detection and puts its library where Show Me looks for it:
#   linux    target/release/libonnxruntime.so.1   (beside the program)
#   windows  target/x86_64-pc-windows-gnu/release/onnxruntime/onnxruntime.dll
#   android  android/app/src/main/jniLibs/<abi>/libonnxruntime.so (arm64-v8a, x86_64)
#   vcruntime  the Visual C++ runtime DLLs onnxruntime.dll needs, in its folder,
#            from Microsoft's official redistributable (for the portable zip;
#            not beside show-me.exe, see src/detect/vcruntime.rs)
# linux also leaves ONNX Runtime's LICENSE and ThirdPartyNotices.txt in
# target/onnxruntime/ for the release files.
# Without it the program runs as before and says detection needs it.
# Downloads are checked against the hashes below and kept in target/onnxruntime/.
#   tools/onnxruntime.sh [linux] [windows] [android] [vcruntime]
set -euo pipefail
cd "$(dirname "$0")/.."
version=1.32.0
dl=target/onnxruntime/dl
mkdir -p "$dl"

fetch() { # url sha256
  local file="$dl/${1##*/}"
  [ -s "$file" ] || curl -sSfL -o "$file.part" "$1" && { [ -s "$file" ] || mv "$file.part" "$file"; }
  echo "$2  $file" | sha256sum -c --quiet - || { rm -f "$file"; echo "bad download: $1" >&2; exit 1; }
  echo "$file"
}

for target in "${@:-linux}"; do
  case "$target" in
    linux)
      f=$(fetch "https://github.com/microsoft/onnxruntime/releases/download/v$version/onnxruntime-linux-x64-$version.tgz" \
        bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503)
      mkdir -p target/release
      tar xzf "$f" -O "onnxruntime-linux-x64-$version/lib/libonnxruntime.so.$version" > target/release/libonnxruntime.so.1
      tar xzf "$f" -O "onnxruntime-linux-x64-$version/LICENSE" > target/onnxruntime/ONNXRuntime-LICENSE.txt
      tar xzf "$f" -O "onnxruntime-linux-x64-$version/ThirdPartyNotices.txt" > target/onnxruntime/ONNXRuntime-ThirdPartyNotices.txt
      echo "target/release/libonnxruntime.so.1" ;;
    windows)
      f=$(fetch "https://github.com/microsoft/onnxruntime/releases/download/v$version/onnxruntime-win-x64-$version.zip" \
        aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127)
      out=target/x86_64-pc-windows-gnu/release/onnxruntime
      mkdir -p "$out"
      unzip -p "$f" "onnxruntime-win-x64-$version/lib/onnxruntime.dll" > "$out/onnxruntime.dll"
      echo "$out/onnxruntime.dll" ;;
    android)
      f=$(fetch "https://repo1.maven.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/$version/onnxruntime-android-$version.aar" \
        8e8dbb412ed4939675a157702f0c1e3621b436a645af7f7244536ac20bfad628)
      for abi in arm64-v8a x86_64; do
        mkdir -p "android/app/src/main/jniLibs/$abi"
        unzip -p "$f" "jni/$abi/libonnxruntime.so" > "android/app/src/main/jniLibs/$abi/libonnxruntime.so"
        echo "android/app/src/main/jniLibs/$abi/libonnxruntime.so"
      done ;;
    vcruntime)
      # onnxruntime.dll is built with Microsoft's compiler and needs its C++
      # runtime (vcruntime140, vcruntime140_1, msvcp140, msvcp140_1), which
      # not every Windows has. This is the redistributable that winget's
      # Microsoft.VCRedist.2015+.x64 installs, 14.52.37029.0. Its second
      # cabinet (at this offset in this file) holds the packages; a4 is the
      # x64 runtime.
      f=$(fetch "https://download.visualstudio.microsoft.com/download/pr/78d061c5-9ef3-42ab-98ed-3309d1095dc4/9C02C9ED120F671B900E6B9471D890E3B2414117A7E53F4AE2E855466FA2B7C9/VC_redist.x64.exe" \
        9c02c9ed120f671b900e6b9471d890e3b2414117a7e53f4ae2e855466fa2b7c9)
      command -v 7z >/dev/null || { echo "no 7z (package p7zip-full): it unpacks the redistributable" >&2; exit 1; }
      tmp=target/onnxruntime/vcredist
      rm -rf "$tmp" && mkdir -p "$tmp"
      tail -c +629953 "$f" > "$tmp/payload.cab"
      7z x -y -o"$tmp/cabs" "$tmp/payload.cab" >/dev/null
      7z x -y -o"$tmp/x64" "$tmp/cabs/a4" >/dev/null
      out=target/x86_64-pc-windows-gnu/release/onnxruntime
      mkdir -p "$out"
      for dll in vcruntime140 vcruntime140_1 msvcp140 msvcp140_1; do
        cp "$tmp/x64/$dll.dll_amd64" "$out/$dll.dll"
        echo "$out/$dll.dll"
      done
      rm -rf "$tmp" ;;
    *) echo "usage: $0 [linux] [windows] [android] [vcruntime]" >&2; exit 2 ;;
  esac
done
