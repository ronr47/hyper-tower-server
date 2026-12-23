#!/usr/bin/env python3
"""Unified loopback, hardware, ring, and database health check for Dellamarie."""
import os
import sqlite3
import stat
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DB = Path(os.environ.get("SOVEREIGN_MEMORY_DB", str(ROOT / "data" / "sovereign_memory.db")))
RING = Path(os.environ.get("ALETHEIA_RING_PATH", "/dev/shm/aletheia_ring"))

ENDPOINTS = [
    ("router", "http://127.0.0.1:8420/health"),
    ("npu",    "http://127.0.0.1:9932/v1/models"),
    ("vulkan", "http://127.0.0.1:18080/health"),
]


def check_endpoints() -> bool:
    ok = True
    for name, url in ENDPOINTS:
        try:
            with urllib.request.urlopen(url, timeout=2.0) as resp:
                code = resp.status
        except Exception:
            code = 0
        mark = "OK  " if code == 200 else "FAIL"
        print(f"  [{mark}] endpoint/{name:<8} {url} ({code})")
        if code != 200:
            ok = False
    return ok


def check_ring() -> bool:
    if not RING.exists():
        print(f"  [FAIL] ring            missing: {RING}")
        return False
    st = RING.stat()
    mode = stat.S_IMODE(st.st_mode)
    strict = (mode & 0o077) == 0
    mark = "OK  " if strict else "WARN"
    print(f"  [{mark}] ring            {st.st_size // 1024}K mode={oct(mode)}")
    return strict


def check_db() -> bool:
    if not DB.exists():
        print(f"  [FAIL] db              missing: {DB}")
        return False
    conn = sqlite3.connect(str(DB), timeout=3.0)
    try:
        journal = conn.execute("PRAGMA journal_mode;").fetchone()[0]
        count = conn.execute("SELECT COUNT(*) FROM route_events;").fetchone()[0]
        print(f"  [OK  ] db              journal={journal} rows={count} ({DB.name})")
        return True
    finally:
        conn.close()


def check_mem() -> None:
    info = {}
    for line in Path("/proc/meminfo").read_text(encoding="utf-8").splitlines():
        k, v = line.split(":", 1)
        info[k.strip()] = int(v.strip().split()[0]) / (1024 * 1024)
    print(f"  [INFO] memory          avail={info.get('MemAvailable', 0):.1f}Gi / total={info.get('MemTotal', 0):.1f}Gi  swap_free={info.get('SwapFree', 0):.1f}Gi")


def main() -> int:
    print("=== SOVEREIGN DOCTOR // Dellamarie.localdomain ===")
    ok_ep = check_endpoints()
    ok_ring = check_ring()
    ok_db = check_db()
    check_mem()
    return 0 if (ok_ep and ok_ring and ok_db) else 1


if __name__ == "__main__":
    sys.exit(main())
