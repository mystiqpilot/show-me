#!/usr/bin/env bash
# Fetches ONNX Runtime (MIT, Microsoft's official builds) for object
# detection and puts its library where Show Me looks for it:
#   linux    target/release/libonnxruntime.so.1   (beside the program)
#   windows  target/x86_64-pc-windows-gnu/release/onnxruntime.dll
#   android  android/app/src/main/jniLibs/<abi>/libonnxruntime.so (arm64-v8a, x86_64)
# Without it the program runs as before and says detection needs it.
# Downloads are checked against the hashes below and kept in target/onnxruntime/.
#   tools/onnxruntime.sh [linux] [windows] [android]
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
      echo "target/release/libonnxruntime.so.1" ;;
    windows)
      f=$(fetch "https://github.com/microsoft/onnxruntime/releases/download/v$version/onnxruntime-win-x64-$version.zip" \
        aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127)
      out=target/x86_64-pc-windows-gnu/release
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
    *) echo "usage: $0 [linux] [windows] [android]" >&2; exit 2 ;;
  esac
done
