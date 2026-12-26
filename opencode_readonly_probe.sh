#!/usr/bin/env bash
set -u

MODEL="llama/local-model"
BASE="http://127.0.0.1:18080"
STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/opencode_gate_${STAMP}}"
mkdir -p "$OUT"

SLOTS_BEFORE="$(curl -sf --max-time 3 "$BASE/slots" || true)"
printf '%s\n' "$SLOTS_BEFORE" > "$OUT/slots_before.json"

PROMPT='Read-only check: summarize the repository layout from existing context only. Do NOT edit files, do NOT run shell commands, and reply in one sentence.'

T0_NS="$(date +%s%N)"
set +e
opencode run --model "$MODEL" --format json "$PROMPT" > "$OUT/stdout.jsonl" 2> "$OUT/stderr.log"
RC=$?
set -e
T1_NS="$(date +%s%N)"

LATENCY_MS="$(( (T1_NS - T0_NS) / 1000000 ))"
TOOL_HITS="$(grep -ciE '"type"[[:space:]]*:[[:space:]]*"(tool_use|tool_call|tool_result)"|"tool":|"toolCall"|"toolResult"' "$OUT/stdout.jsonl" 2>/dev/null || true)"
TOOL_EXECUTED="NO"
if [ "${TOOL_HITS:-0}" -gt 0 ]; then
  TOOL_EXECUTED="YES"
fi

SLOTS_AFTER="$(curl -sf --max-time 3 "$BASE/slots" || true)"
printf '%s\n' "$SLOTS_AFTER" > "$OUT/slots_after.json"

printf 'MODEL=%s | EXIT=%s | LATENCY_MS=%s | TOOL_EXECUTED=%s | TOOL_HITS=%s | OUT=%s\n' \
  "$MODEL" "$RC" "$LATENCY_MS" "$TOOL_EXECUTED" "${TOOL_HITS:-0}" "$OUT" | tee "$OUT/summary.txt"
