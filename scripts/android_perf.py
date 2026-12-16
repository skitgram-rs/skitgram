"""Sample SkitGram Public frame intervals and process memory during manual use.

Only foreground samples are counted. No input, logcat, screenshots or app data.
SurfaceFlinger tracks presentation, not input latency. Gaps can include idle time.
"""
import argparse
import json
import math
import re
import subprocess
import time

PACKAGE = "app.skitgram.publicbeta"
LAYER = re.compile(re.escape(PACKAGE) + r"/app\.skitgram\.demo\.SkitActivity#\d+")


def frames(raw):
    for line in raw.splitlines():
        fields = line.split()
        if len(fields) == 3 and fields[1].isdigit():
            presented = int(fields[1])
            if 0 < presented < 2**63 - 1:
                yield presented


def memory(raw):
    return {key: round(int(kib) / 1024, 1) for key, kib in re.findall(
        r"(TOTAL PSS|TOTAL RSS|Native Heap|Graphics):\s+(\d+)", raw
    )}


def summary(values):
    data = sorted(values)
    if not data:
        return None
    return dict(n=len(data), p50=round(data[(len(data)-1)//2], 2),
                p95=round(data[math.ceil(.95*len(data))-1], 2), peak=round(data[-1], 2))


def sample(adb, seconds):
    def shell(*args):
        return subprocess.check_output([adb, "shell", *args], timeout=10).decode(errors="replace")

    end = time.monotonic() + seconds
    next_mem = 0
    layer = None
    last = 0
    gaps = 0
    intervals = []
    readings = {}
    while time.monotonic() < end:
        if PACKAGE + "/" not in shell("dumpsys window | grep mCurrentFocus || true"):
            layer = None
            time.sleep(1)
            continue
        layers = LAYER.findall(shell("dumpsys SurfaceFlinger --list"))
        current = layers[-1] if layers else None
        if current:
            times = list(frames(shell("dumpsys", "SurfaceFlinger", "--latency", current)))
            # The first snapshot includes pre-test frames. Later snapshots
            # overlap, or can lose frames when the system ring wraps.
            if current != layer or not last:
                last = max(times, default=0)
            else:
                for t in times:
                    if t <= last:
                        continue
                    ms = (t - last) / 1e6
                    if ms < 250:
                        intervals.append(ms)
                    else:
                        gaps += 1
                    last = t
        layer = current
        if time.monotonic() >= next_mem:
            for name, value in memory(shell("dumpsys", "meminfo", PACKAGE)).items():
                readings.setdefault(name, []).append(value)
            next_mem = time.monotonic() + 5
        time.sleep(.5)
    return dict(present_ms=summary(intervals), gaps_ge_250ms=gaps,
                memory_mib={k: summary(v) for k, v in readings.items()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--seconds", type=int, default=45)
    args = parser.parse_args()
    print(json.dumps(sample(args.adb, args.seconds), indent=2))
