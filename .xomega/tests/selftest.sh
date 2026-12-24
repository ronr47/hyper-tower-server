#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
xo=.xomega/bin/xo
python3 "$xo" verify >/dev/null
[[ "$(python3 "$xo" status | head -1)" == "gate: G0" ]]
out=$(echo '{"tool_name":"Write","tool_input":{"file_path":"src/main.rs"}}' | python3 "$xo" hook pre-tool)
grep -q '"deny"' <<<"$out"
out=$(echo '{"tool_name":"Write","tool_input":{"file_path":".xomega/ledger/open.tsv"}}' | python3 "$xo" hook pre-tool)
grep -q '"allow"' <<<"$out"
if echo '{}' | python3 "$xo" hook stop 2>/dev/null; then echo "stop should block at G0" >&2; exit 1; fi
python3 "$xo" ledger add unknowns 'U1|target archetype|BLOCKING|G0|' >/dev/null
if python3 "$xo" gate enter G1 >/dev/null 2>&1; then echo "G0->G1 should block" >&2; exit 1; fi
echo "[PASS] selftest"
