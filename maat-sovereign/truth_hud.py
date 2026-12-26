#!/usr/bin/env python3
import argparse
import math
import subprocess
import sys
import time
from pathlib import Path
def psi(resource):
    lines = Path("/proc/pressure", resource).read_text().splitlines()
    some = next(line for line in lines if line.startswith("some "))
    value = float(
        dict(item.split("=") for item in some.split()[1:])["avg10"]
    )
    if not math.isfinite(value) or not 0 <= value <= 100:
        raise ValueError("invalid pressure counter")
    return value
def main():
    p = argparse.ArgumentParser()
    p.add_argument("--interval", type=float, default=1)
    p.add_argument("--cpu-warn", type=float, default=50)
    p.add_argument("--mem-warn", type=float, default=10)
    p.add_argument("--io-warn", type=float, default=20)
    p.add_argument("--arena")
    p.add_argument("--once", action="store_true")
    a = p.parse_args()
    limits = (a.cpu_warn, a.mem_warn, a.io_warn)
    if (
        not math.isfinite(a.interval)
        or a.interval < 0.1
        or any(not math.isfinite(v) or not 0 <= v <= 100 for v in limits)
    ):
        p.error("invalid interval or threshold")
    previous = ()
    while True:
        try:
            values = tuple(psi(r) for r in ("cpu", "memory", "io"))
        except (OSError, ValueError, KeyError, StopIteration) as e:
            print(f"UNKNOWN pressure: {e}", file=sys.stderr)
            return 2
        mask = tuple(
            i for i, (v, t) in enumerate(zip(values, limits))
            if v > t
        )
        if mask and mask != previous:
            print(
                "VIOLATION " + " ".join(
                    f"{r}={v:.2f}%"
                    for i, (r, v) in enumerate(
                        zip(("cpu", "mem", "io"), values)
                    )
                    if i in mask
                ),
                flush=True,
            )
            if a.arena:
                try:
                    subprocess.run(
                        [
                            str(Path(__file__).with_name("arena_pulse").resolve()),
                            "emit", a.arena,
                            str(sum(1 << i for i in mask)),
                            str(round(max(values[i] for i in mask) * 100)),
                            "20",
                        ],
                        check=True,
                    )
                except (OSError, subprocess.CalledProcessError) as e:
                    print(f"ARENA_ERROR {e}", file=sys.stderr)
                    return 2
        previous = mask
        if a.once:
            return int(bool(mask))
        time.sleep(a.interval)
if __name__ == "__main__":
    raise SystemExit(main())
