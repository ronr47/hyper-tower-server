#!/usr/bin/env python3
import os
import sys
import time


def read_cpu_ticks():
    with open("/proc/stat", "r", encoding="utf-8") as f:
        parts = f.readline().split()[1:]
    vals = [int(x) for x in parts]
    idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
    total = sum(vals)
    return idle, total


def read_mem_mb():
    info = {}
    with open("/proc/meminfo", "r", encoding="utf-8") as f:
        for line in f:
            k, v = line.split(":", 1)
            info[k] = int(v.strip().split()[0]) // 1024
    total = info.get("MemTotal", 0)
    avail = info.get("MemAvailable", 0)
    return total - avail, total


def read_load():
    with open("/proc/loadavg", "r", encoding="utf-8") as f:
        return f.read().split()[:3]


def main():
    samples = int(sys.argv[1]) if len(sys.argv) > 1 else 5
    interval = float(sys.argv[2]) if len(sys.argv) > 2 else 0.5
    is_tty = sys.stdout.isatty()
    prev_idle, prev_total = read_cpu_ticks()
    lines = 3

    for i in range(samples):
        time.sleep(interval)
        idle, total = read_cpu_ticks()
        d_idle = max(0, idle - prev_idle)
        d_total = max(1, total - prev_total)
        cpu_pct = 100.0 * (1.0 - (d_idle / d_total))
        prev_idle, prev_total = idle, total

        used_mb, total_mb = read_mem_mb()
        l1, l5, l15 = read_load()
        ts = time.strftime("%H:%M:%S")

        if is_tty:
            if i > 0:
                sys.stdout.write(f"\x1b[{lines}F")
            sys.stdout.write(
                f"HUD_PULSE {ts} | CPU {cpu_pct:5.1f}% | MEM {used_mb}/{total_mb} MiB | LOAD {l1} {l5} {l15}\x1b[K\n"
                f"STATE     {'NOMINAL' if cpu_pct < 90.0 else 'SATURATED':<9} | PID {os.getpid():<7} | SAMPLE {i+1}/{samples}\x1b[K\n"
                f"CONTRACT  zero-copy /proc | non-TTY structured fallback\x1b[K\n"
            )
            sys.stdout.flush()
        else:
            print(f"ts={ts} sample={i+1}/{samples} cpu_pct={cpu_pct:.1f} mem_used_mib={used_mb} mem_total_mib={total_mb} load={l1},{l5},{l15}")


if __name__ == "__main__":
    main()
