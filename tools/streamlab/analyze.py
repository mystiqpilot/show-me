#!/usr/bin/env python3
"""Stream lab analysis of one run directory: matches every received frame
to the moment it was captured and prints the run's numbers as JSON; writes
timeline.csv (per 0.25 s: frames received, newest frame's age, link rate).

Usage: analyze.py RUNDIR [WARMUP_SECONDS]
"""
import bisect
import json
import math
import sys
from collections import defaultdict


def load(run):
    send, events = [], []
    for line in open(f"{run}/send.csv"):
        parts = line.rstrip("\n").split(",")
        if line.startswith("#"):
            events.append((parts[0][1:], float(parts[1]), ",".join(parts[2:])))
        else:
            send.append((int(parts[0]), int(parts[1]), float(parts[2]), int(parts[3])))
    recv = []
    for line in open(f"{run}/recv.csv"):
        if line.startswith("#"):
            continue
        conn, n, t, idx, pts = line.rstrip("\n").split(",")
        recv.append((int(conn), int(n), float(t), int(idx), float(pts)))
    net = [json.loads(l) for l in open(f"{run}/netem.jsonl")]
    args = open(f"{run}/args.txt").read().split("\n")
    return send, events, recv, net, args


def arg(args, key, default=None):
    for i, a in enumerate(args):
        if a == f"--{key}" and i + 1 < len(args):
            return args[i + 1]
    return default


def pct(values, p):
    if not values:
        return float("nan")
    s = sorted(values)
    return s[min(len(s) - 1, int(round(p / 100 * (len(s) - 1))))]


def main():
    run = sys.argv[1]
    warmup = float(sys.argv[2]) if len(sys.argv) > 2 else 5.0
    send, events, recv, net, args = load(run)
    t0, t_end = send[0][2], send[-1][2]
    capture_fps = float(arg(args, "fps", 30))
    stream_fps = float(arg(args, "stream-fps", capture_fps))

    by_index = defaultdict(list)
    for seq, idx, t, _ in send:
        by_index[idx].append((t, seq))
    times = {k: [t for t, _ in v] for k, v in by_index.items()}

    matched = []  # (arrival, capture, seq, conn, pts)
    unreadable = 0
    for conn, n, t, idx, pts in recv:
        if idx < 0 or idx not in times:
            unreadable += 1
            continue
        pos = bisect.bisect_right(times[idx], t) - 1
        if pos < 0:
            unreadable += 1
            continue
        cap, seq = by_index[idx][pos]
        matched.append((t, cap, seq, conn, pts))

    window = [m for m in matched if m[0] >= t0 + warmup and m[1] <= t_end]
    lat = [m[0] - m[1] for m in window]
    span = (t_end - t0 - warmup)

    # Freezes as a viewer sees them: no new frame for a while.
    arrivals = sorted(m[0] for m in window)
    gaps = [b - a for a, b in zip(arrivals, arrivals[1:])]
    start_gap = (arrivals[0] - (t0 + warmup)) if arrivals else span
    end_gap = (t_end - arrivals[-1]) if arrivals else 0
    all_gaps = [start_gap] + gaps + [end_gap]

    def freezes(limit):
        big = [g for g in all_gaps if g > limit]
        return dict(count=len(big), seconds=round(sum(big), 2), longest=round(max(big, default=0), 2))

    # Time during which the newest picture on screen is more than 1 s old.
    stale = 0.0
    shown = sorted((m[0], m[1]) for m in window)
    newest_cap = None
    marks = shown + [(max(t_end, shown[-1][0] if shown else t_end), None)]
    for (t, cap), (t_next, _) in zip(marks, marks[1:]):
        newest_cap = cap if newest_cap is None else max(newest_cap, cap)
        # age grows from t - newest_cap to t_next - newest_cap
        if t_next - newest_cap > 1.0:
            stale += t_next - max(t, newest_cap + 1.0)

    # Stream timeline vs capture clock: how far the timestamps fall behind.
    drift = []
    for conn in sorted({m[3] for m in matched}):
        ms = [m for m in matched if m[3] == conn and not math.isnan(m[4])]
        if len(ms) > 2:
            first = ms[0]
            d = [(m[4] - first[4]) - (m[1] - first[1]) for m in ms]
            drift.append(dict(conn=conn, end=round(d[-1], 2), min=round(min(d), 2)))

    starts = [e for e in events if e[0] == "start"]
    fails = [e[2] for e in events if e[0] == "fail"]
    distinct = len({m[2] for m in window})
    summary = dict(
        run=run,
        seconds=round(span, 1),
        frames_expected=int(span * stream_fps),
        frames_received=distinct,
        delivered=round(distinct / max(1, span * stream_fps), 3),
        latency_ms=dict(p50=round(pct(lat, 50) * 1000), p95=round(pct(lat, 95) * 1000),
                        p99=round(pct(lat, 99) * 1000), max=round(max(lat, default=float("nan")) * 1000)),
        stale_over_1s=round(stale, 1),
        freeze_300ms=freezes(0.3),
        freeze_1s=freezes(1.0),
        sender_dropped=send[-1][3],
        connections=len(starts),
        failures=fails[:5],
        timestamp_drift=drift,
        unreadable=unreadable,
    )
    print(json.dumps(summary))

    # Timeline for charts.
    bins = defaultdict(lambda: [0, None])
    for t, cap, *_ in matched:
        b = int((t - t0) / 0.25)
        bins[b][0] += 1
        age = t - cap
        bins[b][1] = age if bins[b][1] is None else max(bins[b][1], age)
    rates = sorted((e["t"] - t0, 0 if e["loss"] >= 100 else e["rate_mbit"]) for e in net)
    with open(f"{run}/timeline.csv", "w") as f:
        f.write("t,frames,max_age_ms,link_mbit\n")
        for b in range(int((t_end - t0) / 0.25) + 1):
            t = b * 0.25
            i = bisect.bisect_right([r[0] for r in rates], t) - 1
            rate = rates[i][1] if i >= 0 else ""
            n, age = bins.get(b, [0, None])
            f.write(f"{t:.2f},{n},{'' if age is None else round(age * 1000)},{rate}\n")


if __name__ == "__main__":
    main()
