#!/usr/bin/env python3
"""Zero-daemon SQLite WAL memory and route telemetry store for Dellamarie."""
import json
import os
import sqlite3
import time
from pathlib import Path
from typing import Any, Optional

DEFAULT_DB = Path(os.environ.get("SOVEREIGN_MEMORY_DB", "~/.local/share/sovereign/sovereign_memory.db")).expanduser()


class SovereignMemory:
    def __init__(self, db_path: Path = DEFAULT_DB) -> None:
        self.db_path = Path(db_path)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._conn = sqlite3.connect(str(self.db_path), timeout=5.0, isolation_level=None)
        self._conn.row_factory = sqlite3.Row
        self._init_schema()

    def _init_schema(self) -> None:
        self._conn.executescript(
            """
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA busy_timeout=5000;

            CREATE TABLE IF NOT EXISTS route_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts REAL NOT NULL,
                prompt_chars INTEGER NOT NULL,
                stream INTEGER NOT NULL DEFAULT 0,
                arm TEXT NOT NULL,
                model TEXT NOT NULL,
                upstream TEXT NOT NULL,
                reason TEXT NOT NULL,
                status INTEGER NOT NULL,
                latency_ms REAL NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_route_ts ON route_events(ts);
            CREATE INDEX IF NOT EXISTS idx_route_arm ON route_events(arm);

            CREATE TABLE IF NOT EXISTS memory_kv (
                namespace TEXT NOT NULL,
                key TEXT NOT NULL,
                value_json TEXT NOT NULL,
                updated_ts REAL NOT NULL,
                PRIMARY KEY (namespace, key)
            );
            """
        )

    def record_route(
        self,
        *,
        prompt_chars: int,
        arm: str,
        model: str,
        upstream: str,
        reason: str,
        status: int,
        latency_ms: float,
        stream: bool = False,
        ts: Optional[float] = None,
    ) -> None:
        self._conn.execute(
            """
            INSERT INTO route_events
                (ts, prompt_chars, stream, arm, model, upstream, reason, status, latency_ms)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (ts if ts is not None else time.time(), int(prompt_chars), int(stream), arm, model, upstream, reason, int(status), float(latency_ms)),
        )

    def put_fact(self, namespace: str, key: str, value: Any) -> None:
        self._conn.execute(
            """
            INSERT INTO memory_kv (namespace, key, value_json, updated_ts)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(namespace, key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_ts = excluded.updated_ts
            """,
            (namespace, key, json.dumps(value, separators=(",", ":")), time.time()),
        )

    def get_fact(self, namespace: str, key: str, default: Any = None) -> Any:
        row = self._conn.execute(
            "SELECT value_json FROM memory_kv WHERE namespace = ? AND key = ?",
            (namespace, key),
        ).fetchone()
        return json.loads(row["value_json"]) if row else default

    def summary(self, window_s: float = 3600.0) -> list[dict[str, Any]]:
        cutoff = time.time() - window_s
        rows = self._conn.execute(
            """
            SELECT arm, COUNT(*) AS n,
                   ROUND(AVG(latency_ms), 2) AS avg_ms,
                   ROUND(MAX(latency_ms), 2) AS max_ms,
                   SUM(CASE WHEN status >= 400 THEN 1 ELSE 0 END) AS errors
            FROM route_events
            WHERE ts >= ?
            GROUP BY arm
            """,
            (cutoff,),
        ).fetchall()
        return [dict(r) for r in rows]

    def close(self) -> None:
        self._conn.close()


if __name__ == "__main__":
    mem = SovereignMemory()
    print(json.dumps({"db": str(mem.db_path), "last_hour": mem.summary(3600.0)}, indent=2))
    mem.close()
