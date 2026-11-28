#!/bin/bash
# Builds the Android app: the Rust library for each ABI, then the debug APK.
#
#   android/build.sh            # arm64-v8a (phones) and x86_64 (emulator)
#   android/build.sh x86_64     # one ABI only
#
# ffmpeg for Android is built separately and rarely: android/ffmpeg/build.sh.
# Needs: Rust targets aarch64-linux-android / x86_64-linux-android, cargo-ndk,
# the Android SDK with NDK 27.2 and JDK 17 or newer.
here="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$here")"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/27.2.12479018}"

abis=("$@")
[ ${#abis[@]} -eq 0 ] && abis=(arm64-v8a x86_64)
targets=()
for abi in "${abis[@]}"; do
  targets+=(-t "$abi")
  if [ ! -f "$here/app/src/main/jniLibs/$abi/libffmpeg.so" ]; then
    echo "ffmpeg for $abi is missing: run android/ffmpeg/build.sh $abi first" >&2
    exit 1
  fi
done

cd "$root" || exit 1
cargo ndk "${targets[@]}" -P 26 -o "$here/app/src/main/jniLibs" build --release --lib || exit 1

[ -f "$here/local.properties" ] || echo "sdk.dir=$ANDROID_HOME" > "$here/local.properties"
cd "$here" || exit 1
./gradlew --quiet assembleDebug || exit 1
ls -l "$here"/app/build/outputs/apk/debug/*.apk
