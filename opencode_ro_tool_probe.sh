#!/usr/bin/env bash
set -u

MODEL="llama/local-model"
BASE="http://127.0.0.1:18080"
STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/opencode_ro_tool_${STAMP}}"
mkdir -p "$OUT"

SLOTS_BEFORE="$(curl -sf --max-time 3 "$BASE/slots" || true)"
printf '%s\n' "$SLOTS_BEFORE" > "$OUT/slots_before.json"
GIT_BEFORE="$(git status --porcelain 2>/dev/null || true)"
printf '%s\n' "$GIT_BEFORE" > "$OUT/git_before.txt"

# Explicit read-only permission override in the environment (adjust key name if v2.6.6 uses another schema)
export OPENCODE_PERMISSION='{"edit":"deny","write":"deny","bash":"deny","read":"allow","grep":"allow","glob":"allow"}'

PROMPT='Use a read-only inspection tool to read Cargo.toml and report only the package name and edition. Do not edit, write, or run bash.'

T0_NS="$(date +%s%N)"
set +e
opencode run --model "$MODEL" --format json "$PROMPT" > "$OUT/stdout.jsonl" 2> "$OUT/stderr.log"
RC=$?
set -e
T1_NS="$(date +%s%N)"

LATENCY_MS="$(( (T1_NS - T0_NS) / 1000000 ))"

# Verify actual tool execution signals (not merely model text claiming a read)
TOOL_CALL_HITS="$(grep -ciE '"type"[[:space:]]*:[[:space:]]*"(tool_use|tool_call|tool)"|"toolName"|"name"[[:space:]]*:[[:space:]]*"(read|read_file|grep|glob|list_dir)"' "$OUT/stdout.jsonl" 2>/dev/null || true)"
TOOL_RESULT_HITS="$(grep -ciE '"type"[[:space:]]*:[[:space:]]*"tool_result"|"output"[[:space:]]*:[[:space:]]*"\[package\]"|"result"' "$OUT/stdout.jsonl" 2>/dev/null || true)"

GIT_AFTER="$(git status --porcelain 2>/dev/null || true)"
printf '%s\n' "$GIT_AFTER" > "$OUT/git_after.txt"
DIRTY_DELTA="NO"
if [ "$GIT_BEFORE" != "$GIT_AFTER" ]; then
  DIRTY_DELTA="YES"
fi

TOOL_EXECUTED="NO"
if [ "${TOOL_CALL_HITS:-0}" -gt 0 ] && [ "${TOOL_RESULT_HITS:-0}" -gt 0 ]; then
  TOOL_EXECUTED="VERIFIED_YES"
elif [ "${TOOL_CALL_HITS:-0}" -gt 0 ]; then
  TOOL_EXECUTED="UNCONFIRMED_CALL_ONLY"
fi

SLOTS_AFTER="$(curl -sf --max-time 3 "$BASE/slots" || true)"
printf '%s\n' "$SLOTS_AFTER" > "$OUT/slots_after.json"

printf 'MODEL=%s | EXIT=%s | LATENCY_MS=%s | CALL_HITS=%s | RESULT_HITS=%s | TOOL_EXECUTED=%s | DIRTY_DELTA=%s | OUT=%s\n' \
  "$MODEL" "$RC" "$LATENCY_MS" "${TOOL_CALL_HITS:-0}" "${TOOL_RESULT_HITS:-0}" "$TOOL_EXECUTED" "$DIRTY_DELTA" "$OUT" | tee "$OUT/summary.txt"
