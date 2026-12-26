#!/usr/bin/env python3
"""Backfill legacy route_audit.jsonl into self-contained data/sovereign_memory.db."""
import json
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
from sovereign_memory import SovereignMemory

SRC = Path(os.environ.get("LEGACY_LOG_PATH", "~/.local/share/sovereign/route_audit.jsonl")).expanduser()
DB = Path(os.environ.get("SOVEREIGN_MEMORY_DB", str(ROOT / "data" / "sovereign_memory.db")))


def main() -> None:
    if not SRC.exists():
        print(f"[SKIP] No legacy log at {SRC}")
        return
    mem = SovereignMemory(DB)
    inserted = skipped = 0
    try:
        for raw in SRC.read_text(encoding="utf-8").splitlines():
            raw = raw.strip()
            if not raw:
                continue
            try:
                r = json.loads(raw)
            except json.JSONDecodeError:
                skipped += 1
                continue
            up = str(r.get("upstream") or r.get("target") or "unknown")
            arm = str(r.get("arm") or ("npu" if "9932" in up else "vulkan"))
            model = str(r.get("model") or ("qwen2.5-1.5b-npu" if arm == "npu" else "qwen3-8b"))
            mem.record_route(
                ts=float(r["ts"]) if r.get("ts") is not None else None,
                prompt_chars=int(r.get("prompt_chars", 0)),
                stream=bool(r.get("stream", False)),
                arm=arm,
                model=model,
                upstream=up,
                reason=str(r.get("reason", "legacy")),
                status=int(r.get("status", 200)),
                latency_ms=float(r.get("latency_ms", 0.0)),
            )
            inserted += 1
        print(json.dumps({"src": str(SRC), "db": str(DB), "inserted": inserted, "skipped": skipped, "last_24h": mem.summary(86400.0)}, indent=2))
    finally:
        mem.close()


if __name__ == "__main__":
    main()
