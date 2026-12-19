"""Sample SkitGram Public frame intervals and process memory during manual use.

Only foreground samples are counted. No input, logcat, screenshots or app data.
SurfaceFlinger tracks presentation, not input latency. Gaps can include idle time.
"""
import argparse
import json
import math
import re
import shlex
import subprocess
import time

PUBLIC = "app.skitgram.publicbeta"
LAB = "app.skitgram.glasslab"


def activity_layers(raw, package=PUBLIC):
    # The full SurfaceFlinger layer name is required, including SurfaceView or
    # BLAST prefixes/suffixes. Test newest layers first; containers can be idle.
    return list(dict.fromkeys(line.strip() for line in raw.splitlines()
                             if package + "/" in line and "SkitActivity" in line))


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


def adb_shell(adb, *args):
    return subprocess.check_output([adb, "shell", *args], timeout=10).decode(errors="replace")


def display_modes(raw):
    # Return only numeric mode data, never the device name or other policy fields.
    display = next((line for line in raw.splitlines() if "type INTERNAL" in line
                    and "supportedRefreshRates [" in line), "")
    supported = re.search(r"supportedRefreshRates \[([0-9., ]+)\]", display)
    active = re.search(r"renderFrameRate ([0-9.]+)", display)
    return dict(supported_hz=[round(float(v), 2) for v in supported[1].split(",")]
                              if supported else [],
                active_hz=round(float(active[1]), 2) if active else None)


def sample(adb, seconds, fps=120, package=PUBLIC):
    def shell(*args):
        return adb_shell(adb, *args)

    end = time.monotonic() + seconds
    next_mem = 0
    layer = None
    last = 0
    gaps = 0
    intervals = []
    readings = {}
    display_periods = set()
    budget_ms = 1000 / fps
    lost_overlap = 0
    while time.monotonic() < end:
        if package + "/" not in shell("dumpsys window | grep mCurrentFocus || true"):
            layer = None
            time.sleep(1)
            continue
        layers = activity_layers(shell("dumpsys SurfaceFlinger --list"), package)
        current, times, period = None, [], None
        # The presenting native surface has fresh values. A stale wrapper
        # layer may still have timings while the actual surface has moved.
        for candidate in reversed(layers[-6:]):
            output = shell("dumpsys SurfaceFlinger --latency " + shlex.quote(candidate))
            data = list(frames(output))
            if data and (not times or max(data) > max(times)):
                current, times = candidate, data
                lines = output.splitlines()
                period = int(lines[0]) if lines and lines[0].isdigit() else None
        if period and 2_500_000 <= period <= 55_000_000:
            display_periods.add(round(1e9 / period, 1))
        if current:
            # The first snapshot includes pre-test frames. Later snapshots
            # overlap, or can lose frames when the system ring wraps.
            if current != layer or not last:
                last = max(times, default=0)
            else:
                # A nonoverlapping snapshot lost its ring-buffer boundary.
                # Never turn the gap across missing slots into a long frame.
                if min(times) > last:
                    lost_overlap += 1
                    last = min(times)
                for t in sorted(set(times)):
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
            for name, value in memory(shell("dumpsys", "meminfo", package)).items():
                readings.setdefault(name, []).append(value)
            next_mem = time.monotonic() + 5
        # Ring buffers typically hold 128 samples: poll faster than one
        # second so a moving 120+ Hz viewport needn't lose a snapshot.
        time.sleep(.35)
    near_budget = sum(delta <= budget_ms * 1.10 for delta in intervals)
    return dict(present_ms=summary(intervals), target_fps=fps,
                within_budget_plus_10pct_pct=round(100 * near_budget / len(intervals), 2)
                    if intervals else None,
                reported_display_hz=sorted(display_periods), gaps_ge_250ms=gaps,
                snapshots_without_overlap=lost_overlap,
                memory_mib={k: summary(v) for k, v in readings.items()})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--seconds", type=int, default=45)
    parser.add_argument("--fps", type=int, default=120,
                        help="target budget for reporting (not a device setting)")
    parser.add_argument("--package", choices=[PUBLIC, LAB], default=PUBLIC)
    parser.add_argument("--display-only", action="store_true",
                        help="read display modes without querying or opening an app")
    args = parser.parse_args()
    if not 24 <= args.fps <= 360 or args.seconds <= 0:
        parser.error("fps must be 24-360 and seconds must be positive")
    result = (display_modes(adb_shell(args.adb, "dumpsys", "display")) if args.display_only
              else sample(args.adb, args.seconds, args.fps, args.package))
    print(json.dumps(result, indent=2))
