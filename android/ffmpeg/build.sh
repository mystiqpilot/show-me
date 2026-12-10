#!/usr/bin/env bash
# Cross-compiles a minimal static `ffmpeg` executable for Android and installs it as
# android/app/src/main/jniLibs/<abi>/libffmpeg.so (an executable named lib*.so, because
# Android only extracts such files from the APK to the native library directory).
#
# Usage: ./build.sh [abi ...]        default: arm64-v8a x86_64
# Re-runnable: sources are cloned once, each step is skipped when its result exists.
#   FORCE=1 ./build.sh     rebuild everything (wipes .work/<abi>, keeps sources)
#
# Components: x264 (GPL), mbedTLS (rtmps), FFmpeg with a minimal component set.
set -euo pipefail

# ---- pinned versions -------------------------------------------------------
FFMPEG_TAG=n8.1.3      # 150ba6dd... see `git -C .work/src/ffmpeg rev-parse HEAD`
MBEDTLS_TAG=mbedtls-3.6.8
X264_BRANCH=stable     # pinned to commit below
X264_COMMIT=b35605ace3ddf7c1a5d67a2eb553f034aef41d55

NDK=${NDK:-${ANDROID_HOME:-$HOME/Android/Sdk}/ndk/27.2.12479018}
API=26
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WORK=$HERE/.work
SRC=$WORK/src
JNILIBS=$HERE/../app/src/main/jniLibs
TC=$NDK/toolchains/llvm/prebuilt/linux-x86_64
SYSROOT=$TC/sysroot
ABIS=("$@"); [ ${#ABIS[@]} -eq 0 ] && ABIS=(arm64-v8a x86_64)

# Every compile step runs under a memory cap and timeout, so a runaway build
# cannot take the machine down. Without a user systemd (CI runners), only the
# timeout.
if systemd-run --user --scope -q true 2>/dev/null; then
  capped() { systemd-run --user --scope -q -p MemoryMax=6G -p MemorySwapMax=0 timeout 1800 "$@"; }
else
  capped() { timeout 1800 "$@"; }
fi

# ---- sources ---------------------------------------------------------------
mkdir -p "$SRC"
if [ ! -d "$SRC/ffmpeg" ]; then
  git clone --depth 1 --branch "$FFMPEG_TAG" https://github.com/FFmpeg/FFmpeg.git "$SRC/ffmpeg"
fi
if [ ! -d "$SRC/mbedtls" ]; then
  git clone --depth 1 --branch "$MBEDTLS_TAG" --recurse-submodules --shallow-submodules \
    https://github.com/Mbed-TLS/mbedtls.git "$SRC/mbedtls"
fi
if [ ! -d "$SRC/x264" ]; then
  git clone --depth 1 --branch "$X264_BRANCH" https://code.videolan.org/videolan/x264.git "$SRC/x264"
  [ "$(git -C "$SRC/x264" rev-parse HEAD)" = "$X264_COMMIT" ] || \
    echo "WARNING: x264 stable moved: $(git -C "$SRC/x264" rev-parse HEAD) (pinned $X264_COMMIT)"
fi

build_abi() {
  local abi=$1 triple arch cpu cc x264host cmake_abi extra_ff=() extra_x264=()
  case $abi in
    arm64-v8a) triple=aarch64-linux-android; arch=aarch64; x264host=aarch64-linux-android; cpu=armv8-a ;;
    x86_64)    triple=x86_64-linux-android;  arch=x86_64;  x264host=x86_64-linux-android;  cpu=x86-64
               extra_x264=(--disable-asm); extra_ff=(--disable-x86asm) ;;
    *) echo "unsupported ABI $abi" >&2; exit 1 ;;
  esac
  cc=$TC/bin/${triple}${API}-clang
  local W=$WORK/$abi PREFIX=$WORK/$abi/prefix
  [ "${FORCE:-0}" = 1 ] && rm -rf "$W"
  mkdir -p "$W" "$PREFIX"
  local ldflags="-Wl,-z,max-page-size=16384"

  # --- x264: static, PIC, no CLI ---
  if [ ! -f "$PREFIX/lib/libx264.a" ]; then
    rm -rf "$W/x264" && mkdir -p "$W/x264" && cd "$W/x264"
    CC=$cc AR=$TC/bin/llvm-ar RANLIB=$TC/bin/llvm-ranlib STRIP=$TC/bin/llvm-strip \
    "$SRC/x264/configure" --prefix="$PREFIX" --host=$x264host --enable-static --enable-pic \
      --disable-cli --disable-opencl --disable-swscale --disable-lavf --disable-ffms --disable-gpac \
      --disable-lsmash "${extra_x264[@]}" --extra-ldflags="$ldflags"
    capped make -j4
    make install
  fi

  # --- mbedTLS: static, PIC (for rtmps) ---
  if [ ! -f "$PREFIX/lib/libmbedtls.a" ]; then
    rm -rf "$W/mbedtls" && mkdir -p "$W/mbedtls"
    cmake -S "$SRC/mbedtls" -B "$W/mbedtls" -G "Unix Makefiles" \
      -DCMAKE_TOOLCHAIN_FILE="$NDK/build/cmake/android.toolchain.cmake" \
      -DANDROID_ABI=$abi -DANDROID_PLATFORM=android-$API -DCMAKE_BUILD_TYPE=Release \
      -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
      -DENABLE_TESTING=OFF -DENABLE_PROGRAMS=OFF -DUSE_SHARED_MBEDTLS_LIBRARY=OFF \
      -DUSE_STATIC_MBEDTLS_LIBRARY=ON
    capped cmake --build "$W/mbedtls" -j4
    cmake --install "$W/mbedtls"
  fi

  # --- FFmpeg: minimal component set ---
  rm -rf "$W/ffmpeg" && mkdir -p "$W/ffmpeg" && cd "$W/ffmpeg"
  PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig" PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig" \
  "$SRC/ffmpeg/configure" \
    --prefix="$W/ffmpeg-install" \
    --target-os=android --arch=$arch --cpu=$cpu --enable-cross-compile \
    --cc=$cc --cxx=$TC/bin/${triple}${API}-clang++ \
    --nm=$TC/bin/llvm-nm --ar=$TC/bin/llvm-ar --ranlib=$TC/bin/llvm-ranlib --strip=$TC/bin/llvm-strip \
    --sysroot="$SYSROOT" --pkg-config=pkg-config --pkg-config-flags=--static \
    --enable-gpl --enable-version3 --enable-libx264 --enable-mbedtls \
    --enable-jni --enable-mediacodec \
    --enable-static --disable-shared --enable-pic \
    --disable-programs --enable-ffmpeg \
    --disable-doc --disable-debug --enable-small --enable-network \
    --disable-everything \
    --enable-protocol=file,pipe,tcp,udp,tls,rtmp,rtmps \
    --enable-demuxer=rawvideo,mjpeg,matroska,lavfi \
    --enable-decoder=rawvideo,mjpeg,wrapped_avframe,pcm_u8,pcm_s16le,pcm_s32le,pcm_f32le,pcm_f64le \
    --enable-encoder=libx264,aac,h264_mediacodec,wrapped_avframe \
    --enable-muxer=matroska,mp4,mov,flv,null \
    --enable-parser=mjpeg,h264,aac \
    --enable-bsf=h264_mp4toannexb,aac_adtstoasc,extract_extradata,null \
    --enable-indev=lavfi \
    --enable-filter=anullsrc,testsrc2,scale,format,aformat,aresample,null,anull,fps,setpts,asetpts,buffer,buffersink,abuffer,abuffersink \
    --enable-swscale --enable-swresample \
    --extra-cflags="-I$PREFIX/include -fPIC" \
    --extra-ldflags="-L$PREFIX/lib -pie $ldflags" \
    "${extra_ff[@]}"
  capped make -j4
  mkdir -p "$JNILIBS/$abi"
  cp ffmpeg "$JNILIBS/$abi/libffmpeg.so"
  $TC/bin/llvm-strip --strip-unneeded "$JNILIBS/$abi/libffmpeg.so"
  ls -l "$JNILIBS/$abi/libffmpeg.so"
}

for abi in "${ABIS[@]}"; do
  echo "=== $abi ==="; time build_abi "$abi"
done
