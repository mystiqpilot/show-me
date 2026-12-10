#!/bin/bash
# Builds the ffmpeg that goes into the Linux AppImage: an x86_64 program for
# glibc 2.31 and newer with only what Show Me asks of it (x264, NVENC and AMF
# H.264, AAC, PulseAudio input, Matroska/MP4/FLV, RTMP and RTMPS through
# Mbed TLS; UDP only because FFmpeg's Mbed TLS code refers to it). x264 and
# Mbed TLS are linked in; glibc and libpulse come from the
# user's system (libpulse is the PulseAudio client library, also present under
# PipeWire), and NVENC and AMF load the graphics driver's own libraries at run
# time. Built with zig, from the sources android/ffmpeg/build.sh fetched.
#
#   /projects/show-me/tools/ffmpeg-linux.sh   result: target/ffmpeg-linux/ffmpeg
#
# Run it through a path without personal names, as above: the build folder
# shows up in the configure line that ffmpeg prints.
#
# Needs: zig as the `ziglang` Python package (ZIG_PYTHON names the Python that
# has it, default python3), nasm, make, cmake, pkg-config, the PulseAudio
# development headers and libpulse.so.0 to link against, and curl for the
# nv-codec-headers and AMF header packages that tools/ffmpeg-windows.sh uses
# (kept in FFMPEG_DL, default target/ffmpeg-win/dl, downloaded when missing).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$root/android/ffmpeg/.work/src"
work="$root/target/ffmpeg-linux"
prefix="$work/prefix"
dl="${FFMPEG_DL:-$root/target/ffmpeg-win/dl}"
python="${ZIG_PYTHON:-python3}"
ndk="${ANDROID_NDK_HOME:-$HOME/Android/Sdk/ndk/27.2.12479018}"
llvm="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
pulse_lib="${PULSE_LIB:-/usr/lib/x86_64-linux-gnu/libpulse.so.0}"
pulse_include="${PULSE_INCLUDE:-/usr/include/pulse}"
jobs="${JOBS:-4}"
target=x86_64-linux-gnu.2.31

[ -d "$src/ffmpeg" ] && [ -d "$src/x264" ] && [ -d "$src/mbedtls" ] || { echo "run android/ffmpeg/build.sh first (it fetches the sources)" >&2; exit 1; }
[ -f "$pulse_lib" ] && [ -f "$pulse_include/pulseaudio.h" ] || { echo "no PulseAudio library or headers ($pulse_lib, $pulse_include)" >&2; exit 1; }
mkdir -p "$work/bin" "$work/build" "$prefix/include" "$prefix/lib/pkgconfig"

# zig as the C compiler for the glibc 2.31 target, through small wrappers
# that configure scripts can call by name (the configure line keeps them).
for tool in ar ranlib; do
    printf '#!/bin/sh\nexec "%s" -m ziglang %s "$@"\n' "$python" "$tool" > "$work/bin/z$tool"
done
printf '#!/bin/sh\nexec "%s" -m ziglang cc -target %s "$@"\n' "$python" "$target" > "$work/bin/zcc"
chmod +x "$work/bin/zcc" "$work/bin/zar" "$work/bin/zranlib"
ln -sf "$llvm/llvm-nm" "$work/bin/llvm-nm"
ln -sf "$llvm/llvm-strip" "$work/bin/llvm-strip"
export PATH="$work/bin:$PATH"
command -v nasm >/dev/null || { echo "nasm not found" >&2; exit 1; }
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" PKG_CONFIG_PATH=""

# The two header packages, downloaded once and checked by their hashes.
fetch() { # file url sha256
    [ -f "$dl/$1" ] || { mkdir -p "$dl" && curl -fsSL -o "$dl/$1.part" "$2" && mv "$dl/$1.part" "$dl/$1"; }
    echo "$3  $dl/$1" | sha256sum -c --quiet - || { echo "$1: wrong checksum" >&2; exit 1; }
}
fetch nv-codec-headers-n12.1.14.0.tar.gz https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/n12.1.14.0.tar.gz \
    2fefaa227d2a3b4170797796425a59d1dd2ed5fd231db9b4244468ba327acd0b
fetch AMF-headers-v1.5.3.tar.gz https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/v1.5.3/AMF-headers-v1.5.3.tar.gz \
    0f521ad98041f8001147cded4a660127f18b1c27a801a5cd691bda1fa48381be

echo "== headers"
rm -rf "$work/build/nv" "$work/build/amf"
mkdir -p "$work/build/nv" "$work/build/amf"
tar xzf "$dl/nv-codec-headers-n12.1.14.0.tar.gz" -C "$work/build/nv" --strip-components=1
make -s -C "$work/build/nv" PREFIX="$prefix" install
tar xzf "$dl/AMF-headers-v1.5.3.tar.gz" -C "$work/build/amf" --strip-components=1
rm -rf "$prefix/include/AMF"
cp -r "$work/build/amf/AMF" "$prefix/include/AMF"
# PulseAudio: only its own headers (not the rest of the system's include
# folder, whose newer glibc headers would mix with zig's), and the library to
# link against, which records just "libpulse.so.0".
rm -rf "$prefix/include/pulse"
cp -r "$pulse_include" "$prefix/include/pulse"
ln -sf "$pulse_lib" "$prefix/lib/libpulse.so"
cat > "$prefix/lib/pkgconfig/libpulse.pc" <<EOF
prefix=$prefix
Name: libpulse
Description: PulseAudio client library (from the build system, linked by name)
Version: $(pkg-config --modversion libpulse 2>/dev/null || echo 16.1)
Libs: -L\${prefix}/lib -lpulse
Cflags: -I\${prefix}/include
EOF

echo "== x264"
rm -rf "$work/build/x264"
cp -r "$src/x264" "$work/build/x264"
(
    cd "$work/build/x264"
    CC=zcc AR=zar RANLIB=zranlib AS=nasm ./configure --prefix="$prefix" --host=x86_64-linux-gnu \
        --cross-prefix= --enable-static --enable-pic --disable-cli --disable-opencl --disable-swscale \
        --disable-lavf --disable-ffms --disable-gpac --disable-lsmash
    make -j"$jobs" && make install
)

echo "== Mbed TLS"
rm -rf "$work/build/mbedtls"
cmake -S "$src/mbedtls" -B "$work/build/mbedtls" -G "Unix Makefiles" \
    -DCMAKE_C_COMPILER=zcc -DCMAKE_AR="$work/bin/zar" -DCMAKE_RANLIB="$work/bin/zranlib" \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
    -DENABLE_TESTING=OFF -DENABLE_PROGRAMS=OFF -DUSE_SHARED_MBEDTLS_LIBRARY=OFF \
    -DUSE_STATIC_MBEDTLS_LIBRARY=ON
cmake --build "$work/build/mbedtls" -j"$jobs"
cmake --install "$work/build/mbedtls"

echo "== ffmpeg"
rm -rf "$work/build/ffmpeg"
mkdir -p "$work/build/ffmpeg"
(
    cd "$work/build/ffmpeg"
    # libpulse.so.0 itself needs newer glibc symbols than 2.31 and its own
    # helper library; those are the user's system's business, hence
    # --allow-shlib-undefined.
    "$src/ffmpeg/configure" \
        --prefix="$work/ffmpeg-install" \
        --target-os=linux --arch=x86_64 --enable-cross-compile \
        --cc=zcc --ar=zar --ranlib=zranlib --nm=llvm-nm --strip=llvm-strip \
        --pkg-config=pkg-config \
        --enable-gpl --enable-version3 --enable-libx264 --enable-mbedtls --enable-libpulse \
        --disable-autodetect --enable-pthreads \
        --enable-ffnvcodec --enable-nvenc --enable-amf \
        --enable-static --disable-shared --enable-pic \
        --disable-programs --enable-ffmpeg \
        --disable-doc --disable-debug --enable-small --enable-network \
        --disable-everything \
        --enable-protocol=file,pipe,tcp,udp,tls,rtmp,rtmps \
        --enable-demuxer=rawvideo,mjpeg,matroska,lavfi \
        --enable-decoder=rawvideo,mjpeg,wrapped_avframe,pcm_u8,pcm_s16le,pcm_s32le,pcm_f32le,pcm_f64le \
        --enable-encoder=libx264,h264_nvenc,h264_amf,aac,wrapped_avframe \
        --enable-muxer=matroska,mp4,mov,flv,null \
        --enable-parser=mjpeg,h264,aac \
        --enable-bsf=h264_mp4toannexb,aac_adtstoasc,extract_extradata,null \
        --enable-indev=lavfi,pulse \
        --enable-filter=anullsrc,testsrc2,scale,format,aformat,aresample,null,anull,fps,setpts,asetpts,buffer,buffersink,abuffer,abuffersink,hwupload \
        --enable-swscale --enable-swresample \
        --extra-cflags="-I$prefix/include" \
        --extra-ldflags="-L$prefix/lib -Wl,--allow-shlib-undefined"
    # glibc 2.31 still links sysctl(), so configure finds it, but zig's
    # headers no longer have sys/sysctl.h; Linux does not use it anyway.
    sed -i 's/^#define HAVE_SYSCTL 1$/#define HAVE_SYSCTL 0/' config.h
    make -j"$jobs"
    llvm-strip -o "$work/ffmpeg" ffmpeg
)
ls -l "$work/ffmpeg"
