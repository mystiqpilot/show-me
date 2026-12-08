#!/usr/bin/env python3
"""Picture quality of a stream against its clip: every decoded frame is
matched to its clip frame by the stamp, then SSIM and PSNR are computed on
the luma at a common size, leaving out the stamp strip.

Usage: qscore.py FFMPEG STREAM_FILE REF_CLIP REF_ARGS... -- WxH [vp8]
  REF_ARGS are ffmpeg input options for the clip, e.g.
    -f mjpeg              for an MJPEG clip
    -f rawvideo -pixel_format yuyv422 -video_size 720x576
  With "vp8", the stream is first transcoded the way a WebRTC service might
  (VP8, 1280x720, 20 fps, 2.5 Mbit/s, realtime) and that result is scored.
Prints JSON: frames, ssim mean / 5th percentile, psnr mean.
"""
import json
import subprocess
import sys

import numpy as np
from scipy.ndimage import gaussian_filter



def frames(cmd, w, h):
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    size = w * h
    while True:
        buf = p.stdout.read(size)
        if len(buf) < size:
            break
        yield np.frombuffer(buf, np.uint8).reshape(h, w).astype(np.float64)
    p.wait()


def stamp_of(y):
    """Reads the stamp from the middle of each cell (cell = width / 48)."""
    cell = y.shape[1] / 48
    y0, y1 = int(0.3 * cell), int(0.7 * cell) + 1
    vals = [y[y0:y1, int((c + 0.3) * cell):int((c + 0.7) * cell) + 1].mean() for c in range(16)]
    white, black = vals[0], vals[1]
    if white - black < 60:
        return -1
    value = 0
    for v in vals[2:]:
        value = (value << 1) | int(v > (white + black) / 2)
    return value


def ssim(a, b):
    c1, c2 = (0.01 * 255) ** 2, (0.03 * 255) ** 2
    mu_a, mu_b = gaussian_filter(a, 1.5), gaussian_filter(b, 1.5)
    va = gaussian_filter(a * a, 1.5) - mu_a ** 2
    vb = gaussian_filter(b * b, 1.5) - mu_b ** 2
    cov = gaussian_filter(a * b, 1.5) - mu_a * mu_b
    m = ((2 * mu_a * mu_b + c1) * (2 * cov + c2)) / ((mu_a ** 2 + mu_b ** 2 + c1) * (va + vb + c2))
    return float(m.mean())


def main():
    ffmpeg, stream, clip = sys.argv[1:4]
    sep = sys.argv.index("--")
    ref_args = sys.argv[4:sep]
    w, h = map(int, sys.argv[sep + 1].split("x"))
    vp8 = "vp8" in sys.argv[sep + 2:]
    scale = f"scale={w}:{h}:flags=bicubic,format=gray"
    if vp8:
        # The lab ffmpeg has no libvpx; the system one does.
        dist_cmd = (f"ffmpeg -v error -i {stream} -map 0:v:0 -vf scale=1280:720,fps=20 "
                    "-c:v libvpx -deadline realtime -cpu-used 6 -b:v 2500k -minrate 2500k "
                    "-maxrate 2500k -bufsize 2500k -lag-in-frames 0 -error-resilient 1 -g 40 "
                    f"-f webm - | {ffmpeg} -v error -i - -vf {scale} -f rawvideo -")
        dist = frames(["bash", "-c", dist_cmd], w, h)
    else:
        dist = frames([ffmpeg, "-v", "error", "-i", stream, "-map", "0:v:0", "-vf", scale,
                       "-f", "rawvideo", "-"], w, h)
    ref = frames([ffmpeg, "-v", "error", *ref_args, "-i", clip, "-vf", scale, "-f", "rawvideo", "-"], w, h)
    cut = int(w / 48) + 2  # rows taken by the stamp
    ref_index, ref_frame = -1, None
    scores, psnrs = [], []
    for y in dist:
        idx = stamp_of(y)
        if idx < 0:
            continue
        while ref_index < idx:
            ref_frame = next(ref, None)
            ref_index += 1
            if ref_frame is None:
                break
        if ref_frame is None:
            break
        if ref_index != idx:
            continue
        a, b = y[cut:], ref_frame[cut:]
        scores.append(ssim(a, b))
        mse = float(((a - b) ** 2).mean())
        psnrs.append(99.0 if mse == 0 else 10 * np.log10(255 ** 2 / mse))
    s = np.array(scores)
    print(json.dumps(dict(frames=len(s), ssim=round(float(s.mean()), 4) if len(s) else None,
                          ssim_p5=round(float(np.percentile(s, 5)), 4) if len(s) else None,
                          psnr=round(float(np.mean(psnrs)), 2) if psnrs else None)))


if __name__ == "__main__":
    main()
