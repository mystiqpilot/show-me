#!/usr/bin/env python3
"""Stream lab receiver: an RTMP server (ffmpeg -listen) standing in for the
streaming service. Decodes every frame and logs when it arrived, which clip
frame it shows (read from the stamp cells) and its timestamp in the stream.

Usage: recv.py FFMPEG URL LOG
Log lines: conn,n,unix_seconds,clip_index,pts_seconds  (clip_index -1: unreadable)
           #listen,unix_seconds / #closed,unix_seconds
"""
import re
import subprocess
import sys
import threading
import time

import numpy as np

W, H = 64, 4
SHOWINFO = re.compile(r"n:\s*(\d+)\s+pts:\s*\S+\s+pts_time:\s*([-\d.e]+)")


def decode_stamp(frame):
    cells = frame[1:3].reshape(2, 16, 4)[:, :, 1:3].mean(axis=(0, 2))
    white, black = cells[0], cells[1]
    if white - black < 60:
        return -1
    bits = cells[2:] > (white + black) / 2
    value = 0
    for b in bits:
        value = (value << 1) | int(b)
    return value


def main():
    ffmpeg, url, log_path = sys.argv[1:4]
    out = open(log_path, "w", buffering=1)
    conn = 0
    while True:
        conn += 1
        out.write(f"#listen,{time.time():.6f}\n")
        cmd = [ffmpeg, "-hide_banner", "-loglevel", "info", "-nostats",
               "-flags", "low_delay", "-probesize", "32768",
               "-analyzeduration", "0", "-threads", "1", "-listen", "1", "-f", "flv", "-i", url,
               "-map", "0:v:0", "-vf", "crop=iw/3:iw/48:0:0,scale=64:4:flags=area,format=gray,showinfo",
               "-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"]
        p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        pts = {}
        cond = threading.Condition()

        def read_err():
            for line in p.stderr:
                m = SHOWINFO.search(line.decode("utf-8", "replace"))
                if m:
                    with cond:
                        pts[int(m.group(1))] = float(m.group(2))
                        cond.notify_all()

        t = threading.Thread(target=read_err, daemon=True)
        t.start()
        n = 0
        size = W * H
        while True:
            buf = p.stdout.read(size)
            now = time.time()
            if len(buf) < size:
                break
            index = decode_stamp(np.frombuffer(buf, np.uint8).reshape(H, W).astype(np.float32))
            with cond:
                cond.wait_for(lambda: n in pts, timeout=0.5)
                ts = pts.pop(n, float("nan"))
            out.write(f"{conn},{n},{now:.6f},{index},{ts:.6f}\n")
            n += 1
        p.wait()
        out.write(f"#closed,{time.time():.6f}\n")


if __name__ == "__main__":
    main()
