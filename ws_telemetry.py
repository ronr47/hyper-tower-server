#!/usr/bin/env python3
"""Live PC state WebSocket pulse emitter for sovereign_swarm_v10 (ws://127.0.0.1:8890)."""
import asyncio, json, time

try:
    import websockets
except ImportError:
    raise SystemExit("Run: pip install websockets")

def _cpu_times():
    with open("/proc/stat", "r") as f:
        parts = f.readline().split()[1:]
    vals = list(map(int, parts))
    idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
    return idle, sum(vals)

def _mem_ratio():
    info = {}
    with open("/proc/meminfo", "r") as f:
        for line in f:
            k, v = line.split(":", 1)
            info[k] = int(v.strip().split()[0])
    total = info.get("MemTotal", 1)
    avail = info.get("MemAvailable", total)
    return (total - avail) / total, total // 1024, (total - avail) // 1024

async def handler(ws):
    prev_idle, prev_total = _cpu_times()
    while True:
        await asyncio.sleep(0.5)
        idle, total = _cpu_times()
        d_total = max(1, total - prev_total)
        cpu = 1.0 - (idle - prev_idle) / d_total
        prev_idle, prev_total = idle, total

        mem_ratio, mem_total_mb, mem_used_mb = _mem_ratio()
        load1 = float(open("/proc/loadavg").read().split()[0])

        await ws.send(json.dumps({
            "cpu": round(cpu, 3),
            "mem": round(mem_ratio, 3),
            "mem_used_mb": mem_used_mb,
            "mem_total_mb": mem_total_mb,
            "load1": load1,
            "ts": time.time(),
        }))

async def main():
    print("Live PC telemetry pulsing on ws://127.0.0.1:8890")
    async with websockets.serve(handler, "127.0.0.1", 8890):
        await asyncio.Future()

if __name__ == "__main__":
    asyncio.run(main())
