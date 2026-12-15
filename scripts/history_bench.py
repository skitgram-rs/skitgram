"""Run offline SkitGram release history lab. Results contain synthetic metrics only."""
import argparse
import json
import math
import pathlib
import subprocess
import statistics

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("executable", help="Path to history_bench executable (on device for --adb)")
p.add_argument("output", type=pathlib.Path)
p.add_argument("--adb", help="Path to adb for Android benchmarks")
p.add_argument("--steps", type=int, default=80)
p.add_argument("--sizes", nargs="+", type=int, default=[30,300,600])
p.add_argument("--kinds", nargs="+", default=["short","long","photo"])
p.add_argument("--runs", type=int, default=1)
a = p.parse_args()
a.output.mkdir(exist_ok=True, parents=True)
def distribution(times):
    ordered = sorted(times)
    return dict(n=len(times), **{"p%d_ms"%i:round(ordered[math.ceil(i*len(ordered)/100)-1]/1000,3) for i in [50,95,99]},
                **{"over%d_pct"%hz: round(100*sum(1 for v in times if v*hz>1000000)/len(times),2) for hz in [60,120]})
for n in a.sizes:
    for kind in a.kinds:
        for i in range(a.runs):
            args = ([a.adb,"shell"] if a.adb else [])+[a.executable,str(n),kind,str(a.steps)]
            raw = subprocess.check_output(args, timeout=600).decode("utf-8")
            data = json.loads(raw)
            for row in data:
                row["summary"]={name:distribution([v for s,v in row["frames"] if s==name or name=="all"]) for name in ("slow","fling","reverse","all")}
                print(n,kind,"warm" if row["warm"] else "cold", row["first_us"],row["edit_us"], row["max_mounted"],row["summary"]["all"], flush=True)
            out = a.output / f"{n}-{kind}-{i}.json"
            out.write_text(json.dumps(data,ensure_ascii=False),encoding="utf-8")
