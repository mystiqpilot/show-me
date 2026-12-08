#!/usr/bin/env python3
"""Emulated Starlink uplink for the stream lab, on the loopback device of a
private network namespace (run inside `unshare -Urn`).

Packets to the RTMP port (the uplink) go through a netem with rate, delay
and loss that change every 15 s, as Starlink reallocates satellites and
capacity every 15 s; around each change a short loss burst with extra
delay. Packets from the port (acknowledgements) only get the return delay.
Outages drop everything both ways.

Usage: netem.py setup PORT
       netem.py run PROFILE SECONDS SEED LOG
"""
import json
import random
import subprocess
import sys
import time

# rate in Mbit/s drawn per 15 s period; delays one-way in ms; loss in %.
PROFILES = {
    "clean": dict(rate=(20, 20), up_ms=20, up_step=0, jitter=0, down_ms=20, loss=0.0,
                  burst=False, queue_ms=100, outages=[]),
    "typical": dict(rate=(6, 14), up_ms=22, up_step=10, jitter=4, down_ms=20, loss=0.2,
                    burst=True, queue_ms=100, outages=[(100, 1.5)]),
    "busy": dict(rate=(2.5, 7), up_ms=25, up_step=15, jitter=6, down_ms=22, loss=0.5,
                 burst=True, queue_ms=150, outages=[(50, 2), (140, 2)]),
    "bad": dict(rate=(1.2, 4), up_ms=30, up_step=20, jitter=8, down_ms=25, loss=1.5,
                burst=True, queue_ms=300, outages=[(40, 3), (100, 3), (130, 10)]),
    # A steady link with outages of growing length: TCP backoff, timeouts, retry.
    "outages": dict(rate=(10, 10), up_ms=22, up_step=0, jitter=0, down_ms=20, loss=0.0,
                    burst=False, queue_ms=100, outages=[(30, 5), (70, 15), (120, 40)]),
}
BURST_START_MS, BURST_START_LOSS, BURST_DELAY_MS = 140, 30.0, 40
BURST_END_MS, BURST_END_LOSS = 75, 10.0


def tc(*args):
    subprocess.run(["tc", *args], check=True)


def setup(port):
    subprocess.run(["ip", "link", "set", "lo", "mtu", "1500", "up"], check=True)
    subprocess.run(["ethtool", "-K", "lo", "gso", "off", "tso", "off", "gro", "off"],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    tc("qdisc", "add", "dev", "lo", "root", "handle", "1:", "prio", "bands", "3",
       "priomap", *["2"] * 16)
    tc("qdisc", "add", "dev", "lo", "parent", "1:1", "handle", "10:", "netem", "delay", "20ms")
    tc("qdisc", "add", "dev", "lo", "parent", "1:2", "handle", "20:", "netem", "delay", "20ms")
    tc("filter", "add", "dev", "lo", "parent", "1:", "protocol", "ip", "prio", "1", "u32",
       "match", "ip", "dport", str(port), "0xffff", "flowid", "1:1")
    tc("filter", "add", "dev", "lo", "parent", "1:", "protocol", "ip", "prio", "2", "u32",
       "match", "ip", "sport", str(port), "0xffff", "flowid", "1:2")


def apply(up_ms, jitter, rate_mbit, loss, queue_ms, down_ms, down_loss):
    limit = max(8, int(rate_mbit * 1e6 * queue_ms / 1000 / (1500 * 8)))
    up = ["qdisc", "change", "dev", "lo", "parent", "1:1", "handle", "10:", "netem",
          "delay", f"{up_ms:.1f}ms"]
    if jitter:
        up += [f"{jitter}ms"]
    up += ["rate", f"{int(rate_mbit * 1000)}kbit", "limit", str(limit)]
    if loss:
        up += ["loss", f"{loss}%"]
    tc(*up)
    down = ["qdisc", "change", "dev", "lo", "parent", "1:2", "handle", "20:", "netem",
            "delay", f"{down_ms}ms"]
    if down_loss:
        down += ["loss", f"{down_loss}%"]
    tc(*down)


def run(name, seconds, seed, log_path):
    prof = PROFILES[name]
    rng = random.Random(seed)
    t0 = time.time()
    events = []  # (time offset, kind, params)
    period = 15.0
    base_prev = None
    k = 0
    while k * period < seconds + period:
        rate = rng.uniform(*prof["rate"])
        up = prof["up_ms"] + rng.uniform(0, prof["up_step"])
        base = dict(up_ms=up, jitter=prof["jitter"], rate_mbit=rate, loss=prof["loss"],
                    queue_ms=prof["queue_ms"], down_ms=prof["down_ms"], down_loss=0)
        start = k * period
        if prof["burst"] and k > 0:
            end_burst = dict(base_prev, loss=BURST_END_LOSS)
            events.append((start - BURST_END_MS / 1000, "burst-end", end_burst))
            events.append((start, "burst", dict(base, loss=BURST_START_LOSS,
                                                up_ms=up + BURST_DELAY_MS)))
            events.append((start + BURST_START_MS / 1000, "period", base))
        else:
            events.append((start, "period", base))
        base_prev = base
        k += 1
    for at, length in prof["outages"]:
        # The period active at the outage's end is restored afterwards.
        events.append((at, "outage", dict(up_ms=prof["up_ms"], jitter=0, rate_mbit=prof["rate"][0],
                                          loss=100, queue_ms=prof["queue_ms"],
                                          down_ms=prof["down_ms"], down_loss=100)))
        restore = max((e for e in events if e[1] == "period" and e[0] <= at + length),
                      key=lambda e: e[0])
        events.append((at + length, "restore", restore[2]))
    events.sort(key=lambda e: e[0])
    # Outages win over period changes that fall inside them.
    blocked = [(at, at + length) for at, length in prof["outages"]]
    with open(log_path, "w", buffering=1) as log:
        for offset, kind, params in events:
            if offset > seconds:
                break
            inside = any(a < offset < b for a, b in blocked) and kind not in ("outage", "restore")
            if inside:
                continue
            wait = t0 + offset - time.time()
            if wait > 0:
                time.sleep(wait)
            apply(**params)
            log.write(json.dumps(dict(t=time.time(), kind=kind, **params)) + "\n")


if __name__ == "__main__":
    if sys.argv[1] == "setup":
        setup(int(sys.argv[2]))
    else:
        run(sys.argv[2], float(sys.argv[3]), int(sys.argv[4]), sys.argv[5])
