#!/usr/bin/env python3
"""Zero-dependency terminal telemetry dashboard for hyper-tower-server."""
import argparse
import os
import sqlite3
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DB = Path(os.environ.get("SOVEREIGN_MEMORY_DB", str(ROOT / "data" / "sovereign_memory.db")))
RING = Path(os.environ.get("ALETHEIA_RING_PATH", "/dev/shm/aletheia_ring"))


def fetch_stats(window_s: float) -> tuple[list[dict], list[dict]]:
    if not DB.exists():
        return [], []
    cutoff = time.time() - window_s
    conn = sqlite3.connect(str(DB), timeout=3.0)
    conn.row_factory = sqlite3.Row
    try:
        arms = [
            dict(r) for r in conn.execute(
                """
                SELECT arm, COUNT(*) AS n,
                       ROUND(AVG(latency_ms), 1) AS avg_ms,
                       ROUND(MIN(latency_ms), 1) AS min_ms,
                       ROUND(MAX(latency_ms), 1) AS max_ms,
                       SUM(CASE WHEN status >= 400 OR status = 0 THEN 1 ELSE 0 END) AS err
                FROM route_events WHERE ts >= ? GROUP BY arm ORDER BY arm
                """, (cutoff,)
            ).fetchall()
        ]
        recent = [
            dict(r) for r in conn.execute(
                """
                SELECT ts, arm, model, reason, status, latency_ms, stream
                FROM route_events ORDER BY ts DESC LIMIT 8
                """
            ).fetchall()
        ]
        return arms, recent
    finally:
        conn.close()


def render(window_s: float) -> str:
    arms, recent = fetch_stats(window_s)
    ring_sz = f"{RING.stat().st_size // 1024}K" if RING.exists() else "MISSING"
    now = time.strftime("%H:%M:%S")
    lines = [
        f"HYPER-TOWER-SERVER  //  {now}  //  window={int(window_s)}s  //  ring={ring_sz}",
        "─" * 78,
        f"{'ARM':<10} {'REQ':>6} {'AVG_MS':>9} {'MIN_MS':>9} {'MAX_MS':>9} {'ERR':>6}",
        "─" * 78,
    ]
    if not arms:
        lines.append("  (no route_events in window)")
    for a in arms:
        lines.append(
            f"{a['arm']:<10} {a['n']:>6} {a['avg_ms']:>9.1f} {a['min_ms']:>9.1f} {a['max_ms']:>9.1f} {a['err']:>6}"
        )
    lines += [
        "─" * 78,
        f"{'TIME':<10} {'ARM':<8} {'MODEL':<20} {'REASON':<14} {'ST':>4} {'MS':>8}",
    ]
    for r in recent:
        t = time.strftime("%H:%M:%S", time.localtime(r["ts"]))
        lines.append(
            f"{t:<10} {r['arm']:<8} {r['model'][:20]:<20} {r['reason'][:14]:<14} {r['status']:>4} {r['latency_ms']:>8.1f}"
        )
    return "\n".join(lines)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--window", type=float, default=3600.0, help="Stats window in seconds")
    ap.add_argument("--interval", type=float, default=1.0, help="Refresh interval")
    ap.add_argument("--once", action="store_true", help="Print once and exit")
    args = ap.parse_args()

    is_tty = sys.stdout.isatty() and not args.once
    if not is_tty:
        print(render(args.window))
        return
    try:
        while True:
            sys.stdout.write("\x1b[H\x1b[J" + render(args.window) + "\n")
            sys.stdout.flush()
            time.sleep(args.interval)
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
