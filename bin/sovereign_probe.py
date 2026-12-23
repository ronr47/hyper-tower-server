#!/usr/bin/env python3
"""Zero-dependency health & latency probe for hyper-tower-server."""
import json
import statistics
import sys
import time
import urllib.request

URL = "http://127.0.0.1:8420/v1/chat/completions"


def probe(n: int = 3) -> int:
    latencies = []
    for i in range(n):
        payload = json.dumps({
            "model": "auto",
            "messages": [{"role": "user", "content": "Say ok."}],
            "max_tokens": 8,
        }).encode()
        req = urllib.request.Request(URL, data=payload, headers={"Content-Type": "application/json"})
        t0 = time.perf_counter()
        with urllib.request.urlopen(req, timeout=20) as resp:
            body = json.loads(resp.read().decode())
            dt = (time.perf_counter() - t0) * 1000.0
            latencies.append(dt)
            print(f"  [{i+1}/{n}] route={body.get('x_sovereign_route')} status={resp.status} {dt:.1f}ms")
    p50 = statistics.median(latencies)
    mx = max(latencies)
    print(f"SUMMARY n={n} p50={p50:.1f}ms max={mx:.1f}ms")
    return 0


if __name__ == "__main__":
    sys.exit(probe(int(sys.argv[1]) if len(sys.argv) > 1 else 3))
