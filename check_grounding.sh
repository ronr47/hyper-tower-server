#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "Usage: $0 <opencode_stdout.jsonl>" >&2
  exit 2
fi

JSONL="$1"
if [ ! -f "$JSONL" ]; then
  echo "GROUNDING_ERROR: missing file $JSONL" >&2
  exit 2
fi

python3 - "$JSONL" << 'PY'
import json
import re
import sys

path = sys.argv[1]
lines = []
with open(path, encoding="utf-8") as fh:
    for lineno, raw in enumerate(fh, start=1):
        raw = raw.strip()
        if not raw:
            continue
        try:
            lines.append(json.loads(raw))
        except json.JSONDecodeError as exc:
            print(f"GROUNDING_ERROR: invalid JSONL at line {lineno}: {exc}", file=sys.stderr)
            sys.exit(2)

reads = "\n".join(
    event.get("part", {}).get("state", {}).get("output", "")
    for event in lines
    if event.get("type") == "tool_use" and event.get("part", {}).get("tool") == "read"
)
if not reads:
    print("GROUNDING_FAIL: no read tool output found in JSONL", file=sys.stderr)
    sys.exit(1)

answer = " ".join(
    event.get("part", {}).get("text", "")
    for event in lines
    if event.get("type") == "text"
)
claims = re.findall(r"`([A-Za-z0-9_.-]+)`", answer)
missing = sorted({token for token in claims if token not in reads})

if missing:
    print(f"GROUNDING_FAIL: MISSING_KEYS={missing}", file=sys.stderr)
    sys.exit(1)

print(f"GROUNDING_PASS: checked={len(claims)} unique_claims={len(set(claims))} MISSING_KEYS=NONE")
PY
