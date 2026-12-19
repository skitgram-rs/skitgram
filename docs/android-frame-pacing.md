# Measuring Android glass and scroll

Use a physical device with 120 Hz enabled, Android 12 or later and the same
display/thermal/Power Save configuration for both builds. A display mode or a
120 Hz request alone does not establish 120 FPS.

Confirm the display without opening the app:

```powershell
python scripts/android_perf.py --adb adb --display-only
```

Record a sustained finger scroll/fling during each run (chat list, long
conversation, profile gallery). Repeat the same actions for flat and Liquid
Glass. Use the same data, stop background downloads, then repeat with media
loading to expose contention. Do not mix idle time into the scroll metric.

```powershell
python scripts/android_perf.py --adb adb --seconds 20 --fps 120
adb push scripts/android_frametimeline.pbtxt /data/local/tmp/skitgram-frames.pbtxt
adb shell perfetto --txt -c /data/local/tmp/skitgram-frames.pbtxt -o /data/local/tmp/skitgram-frames.perfetto-trace
adb pull /data/local/tmp/skitgram-frames.perfetto-trace
```

Open the trace in [Perfetto](https://ui.perfetto.dev/) and select the active
scroll interval. Compare expected and actual frame timelines, app deadline
misses and SurfaceFlinger jank. Inspect the active SkitActivity layer, not a
parent or the system UI:

```sql
SELECT present_type, jank_type, COUNT(*) AS frames
FROM actual_frame_timeline_slice
WHERE layer_name LIKE '%app.skitgram.publicbeta%SkitActivity%'
GROUP BY present_type, jank_type
ORDER BY frames DESC;
```

If FrameTimeline has no app-surface slices on that Android build, use the
SurfaceFlinger presentation intervals from the script; do not infer app GPU
time or input latency from them. At 120 FPS the frame spacing target is
8.33 ms. Report p50/p95 interval, deadline misses and actual refresh rate.
The script's >250 ms gaps are reported separately and may include idle time.

## Isolated fixture

The already-existing Glass Lab edition uses a separate package,
app.skitgram.glasslab, and has no Android network permission. It does not need
a Telegram account. It exercises chats, contacts, calls and history with
synthetic data and warms up each pass before recording. Use device approval
before installing or running it; never replace the Public edition with it.
For this edition pass --package app.skitgram.glasslab to the Python script,
and use that name in the Perfetto SQL filter. The fixture's result.json contains
swap intervals and GPU backdrop counters, not display presentation times.
Compare them with the SurfaceFlinger/Perfetto traces before claiming 120 FPS.

Official references: [Android frame-rate voting](https://developer.android.com/media/optimize/performance/frame-rate)
and [Perfetto FrameTimeline](https://perfetto.dev/docs/data-sources/frametimeline).
