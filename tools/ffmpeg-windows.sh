#!/bin/bash
# Cross-builds the ffmpeg.exe that goes into the Windows zip: a static
# x86_64 program with only what Show Me asks of it (x264, NVENC and AMF
# H.264, AAC, DirectShow audio, Matroska/MP4/FLV, RTMP and RTMPS through
# Windows' own TLS). Built with zig as the MinGW compiler, from the ffmpeg
# and x264 sources android/ffmpeg/build.sh fetched.
#
#   /projects/show-me/tools/ffmpeg-windows.sh   result: target/ffmpeg-win/ffmpeg.exe
#
# Run it through a path without personal names, as above: the build folder
# shows up in the configure line that ffmpeg.exe prints.
#
# Needs: zig as the `ziglang` Python package (the one cargo-zigbuild uses;
# ZIG_PYTHON names the Python that has it, default python3), nasm, make,
# pkg-config and curl. It downloads into target/ffmpeg-win/dl/ the header
# packages nv-codec-headers-n12.1.14.0.tar.gz (github.com/FFmpeg/nv-codec-headers)
# and AMF-headers-v1.5.3.tar.gz (github.com/GPUOpen-LibrariesAndSDKs/AMF),
# both MIT, headers only. 12.1 headers keep NVENC working with drivers
# from 531 on.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$root/android/ffmpeg/.work/src"
work="$root/target/ffmpeg-win"
prefix="$work/prefix"
python="${ZIG_PYTHON:-python3}"
ndk="${ANDROID_NDK_HOME:-$HOME/Android/Sdk/ndk/27.2.12479018}"
llvm="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
jobs="${JOBS:-4}"

[ -d "$src/ffmpeg" ] && [ -d "$src/x264" ] || { echo "run android/ffmpeg/build.sh first (it fetches the sources)" >&2; exit 1; }
mkdir -p "$work/bin" "$work/build" "$prefix/include" "$prefix/lib/pkgconfig"

# zig as a MinGW toolchain, through small wrappers configure scripts can call,
# and the NDK's llvm-nm and llvm-strip under their own names. Everything is
# called by name because ffmpeg.exe keeps its configure line inside: no
# builder's folder may appear in it.
for tool in ar ranlib; do
    printf '#!/bin/sh\nexec "%s" -m ziglang %s "$@"\n' "$python" "$tool" > "$work/bin/z$tool"
done
# zig's linker does not know --pic-executable, which ffmpeg's configure adds for
# 64-bit MinGW (a binutils workaround; lld keeps the relocations anyway).
{
    printf '#!/bin/sh\n'
    printf 'for a; do\n    shift\n'
    printf '    case $a in -Wl,--pic-executable,*) a="-Wl,${a#-Wl,--pic-executable,}" ;; esac\n'
    printf '    set -- "$@" "$a"\ndone\n'
    printf 'exec "%s" -m ziglang cc -target x86_64-windows-gnu "$@"\n' "$python"
} > "$work/bin/zcc"
chmod +x "$work/bin/zcc" "$work/bin/zar" "$work/bin/zranlib"
ln -sf "$llvm/llvm-nm" "$work/bin/llvm-nm"
ln -sf "$llvm/llvm-strip" "$work/bin/llvm-strip"
export PATH="$work/bin:$PATH"
command -v nasm >/dev/null || export PATH="$root/target/streamlab/nasm/usr/bin:$PATH"
command -v nasm >/dev/null || { echo "nasm not found" >&2; exit 1; }
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" PKG_CONFIG_PATH=""

# The two header packages, downloaded once and checked by their hashes.
fetch() { # file url sha256
    [ -f "$work/dl/$1" ] || { mkdir -p "$work/dl" && curl -fsSL -o "$work/dl/$1.part" "$2" && mv "$work/dl/$1.part" "$work/dl/$1"; }
    echo "$3  $work/dl/$1" | sha256sum -c --quiet - || { echo "$1: wrong checksum" >&2; exit 1; }
}
fetch nv-codec-headers-n12.1.14.0.tar.gz https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/n12.1.14.0.tar.gz \
    2fefaa227d2a3b4170797796425a59d1dd2ed5fd231db9b4244468ba327acd0b
fetch AMF-headers-v1.5.3.tar.gz https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/v1.5.3/AMF-headers-v1.5.3.tar.gz \
    0f521ad98041f8001147cded4a660127f18b1c27a801a5cd691bda1fa48381be

echo "== headers"
rm -rf "$work/build/nv" "$work/build/amf"
mkdir -p "$work/build/nv" "$work/build/amf"
tar xzf "$work/dl/nv-codec-headers-n12.1.14.0.tar.gz" -C "$work/build/nv" --strip-components=1
make -s -C "$work/build/nv" PREFIX="$prefix" install
tar xzf "$work/dl/AMF-headers-v1.5.3.tar.gz" -C "$work/build/amf" --strip-components=1
rm -rf "$prefix/include/AMF"
cp -r "$work/build/amf/AMF" "$prefix/include/AMF"

echo "== x264"
rm -rf "$work/build/x264"
cp -r "$src/x264" "$work/build/x264"
(
    cd "$work/build/x264"
    CC=zcc AR="zar" RANLIB=zranlib AS=nasm ./configure --prefix="$prefix" --host=x86_64-w64-mingw32 \
        --cross-prefix= --enable-static --disable-cli --disable-opencl --disable-swscale --disable-lavf \
        --disable-ffms --disable-gpac --disable-lsmash
    make -j"$jobs" && make install
)

echo "== ffmpeg"
rm -rf "$work/build/ffmpeg"
mkdir -p "$work/build/ffmpeg"
(
    cd "$work/build/ffmpeg"
    "$src/ffmpeg/configure" \
        --prefix="$work/ffmpeg-install" \
        --target-os=mingw32 --arch=x86_64 --enable-cross-compile \
        --cc=zcc --ar=zar --ranlib=zranlib --nm=llvm-nm --strip=llvm-strip \
        --pkg-config=pkg-config --pkg-config-flags=--static \
        --enable-gpl --enable-version3 --enable-libx264 \
        --disable-autodetect --enable-w32threads --enable-schannel \
        --enable-ffnvcodec --enable-nvenc --enable-amf \
        --enable-static --disable-shared \
        --disable-programs --enable-ffmpeg \
        --disable-doc --disable-debug --enable-small --enable-network \
        --disable-everything \
        --enable-protocol=file,pipe,tcp,tls,rtmp,rtmps \
        --enable-demuxer=rawvideo,mjpeg,matroska,lavfi \
        --enable-decoder=rawvideo,mjpeg,wrapped_avframe,pcm_u8,pcm_s16le,pcm_s32le,pcm_f32le,pcm_f64le \
        --enable-encoder=libx264,h264_nvenc,h264_amf,aac,wrapped_avframe \
        --enable-muxer=matroska,mp4,mov,flv,null \
        --enable-parser=mjpeg,h264,aac \
        --enable-bsf=h264_mp4toannexb,aac_adtstoasc,extract_extradata,null \
        --enable-indev=lavfi,dshow \
        --enable-filter=anullsrc,testsrc2,scale,format,aformat,aresample,null,anull,fps,setpts,asetpts,buffer,buffersink,abuffer,abuffersink,hwupload \
        --enable-swscale --enable-swresample \
        --extra-cflags="-I$prefix/include" \
        --extra-ldflags="-L$prefix/lib -static"
    make -j"$jobs"
    llvm-strip -o "$work/ffmpeg.exe" ffmpeg.exe
)
ls -l "$work/ffmpeg.exe"
