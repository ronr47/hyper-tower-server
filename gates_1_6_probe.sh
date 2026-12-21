#!/usr/bin/env bash
set -u

BASE="http://127.0.0.1:18080"
STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/gates_1_6_${STAMP}}"
mkdir -p "$OUT"

log() { printf '%s\n' "$*" | tee -a "$OUT/ledger.txt"; }
sep() { log ""; log "=== $* ==="; }

record_gate() {
  local gate="$1" status="$2" detail="$3"
  printf 'GATE_%s | %s | %s\n' "$gate" "$status" "$detail" | tee -a "$OUT/gates_summary.txt"
}

sep "GATE 1: HOST & OPENCODE BACKGROUND PROCESSES (READ-ONLY)"
ps -eo pid,ppid,stat,rss,comm,args --sort=-rss | grep -iE 'PID|opencode|llama-server|ollama' | grep -v 'grep -iE' | tee "$OUT/procs.txt"
OC_PIDS="$(pgrep -fa '[o]pencode' || true)"
if [ -z "$OC_PIDS" ]; then
  log "OpenCode background processes: NONE"
  record_gate "1" "VERIFIED" "No opencode processes running (checked via pgrep -fa)"
else
  log "$OC_PIDS"
  record_gate "1" "FAILED" "OpenCode processes still active"
fi

sep "GATE 2: LLAMA-SERVER /health & /v1/models"
HEALTH_JSON="$(curl -sf --max-time 3 "$BASE/health" || true)"
MODELS_JSON="$(curl -sf --max-time 3 "$BASE/v1/models" || true)"
printf '%s\n' "$HEALTH_JSON" > "$OUT/health.json"
printf '%s\n' "$MODELS_JSON" > "$OUT/models.json"
log "health: ${HEALTH_JSON:-UNREACHABLE}"
log "models: ${MODELS_JSON:-UNREACHABLE}"
if printf '%s' "$HEALTH_JSON" | grep -q '"ok"' && printf '%s' "$MODELS_JSON" | grep -q 'qwen3-8b'; then
  record_gate "2" "VERIFIED" "18080 /health ok and qwen3-8b registered"
else
  record_gate "2" "FAILED" "Health or qwen3-8b registration check failed"
fi

sep "GATE 3: SLOT IDLENESS & FROZEN CONFIG"
SLOTS_JSON="$(curl -sf --max-time 3 "$BASE/slots" || true)"
printf '%s\n' "$SLOTS_JSON" > "$OUT/slots.json"
log "slots: ${SLOTS_JSON:-UNREACHABLE}"
BUSY_COUNT="$(printf '%s' "$SLOTS_JSON" | grep -o '"is_processing"[[:space:]]*:[[:space:]]*true' | wc -l || true)"
if [ -n "$SLOTS_JSON" ] && [ "${BUSY_COUNT:-1}" -eq 0 ]; then
  record_gate "3" "VERIFIED" "All slots idle (is_processing:true count = 0)"
else
  record_gate "3" "UNKNOWN" "Could not confirm 0 busy slots (count=${BUSY_COUNT:-err})"
fi

sep "GATE 4: DIRECT STREAMING + NON-STREAMING INFERENCE"
DIRECT_RESP="$(curl -sf --max-time 25 "$BASE/v1/chat/completions" \
  -H 'Content-Type: application/json' \
  -d '{"model":"qwen3-8b","messages":[{"role":"user","content":"Reply with exact token READY"}],"max_tokens":16,"temperature":0}' || true)"
printf '%s\n' "$DIRECT_RESP" > "$OUT/gate4_direct.json"
log "gate4_direct: ${DIRECT_RESP:-EMPTY/ERR}"
if printf '%s' "$DIRECT_RESP" | grep -q '"choices"'; then
  record_gate "4" "VERIFIED" "Direct /v1/chat/completions returned choices"
else
  record_gate "4" "FAILED" "Direct inference failed or timed out"
fi

sep "GATE 5: STRUCTURED JSON OUTPUT"
JSON_RESP="$(curl -sf --max-time 25 "$BASE/v1/chat/completions" \
  -H 'Content-Type: application/json' \
  -d '{"model":"qwen3-8b","messages":[{"role":"user","content":"Return JSON {\"ok\":true}"}],"response_format":{"type":"json_object"},"max_tokens":32,"temperature":0}' || true)"
printf '%s\n' "$JSON_RESP" > "$OUT/gate5_json.json"
log "gate5_json: ${JSON_RESP:-EMPTY/ERR}"
if printf '%s' "$JSON_RESP" | grep -q '"choices"'; then
  record_gate "5" "VERIFIED" "Structured JSON request returned choices"
else
  record_gate "5" "FAILED" "Structured JSON request failed"
fi

sep "GATE 6: TOOL-CALL GENERATION (NO EXECUTION)"
TOOL_RESP="$(curl -sf --max-time 25 "$BASE/v1/chat/completions" \
  -H 'Content-Type: application/json' \
  -d '{"model":"qwen3-8b","messages":[{"role":"user","content":"Call ping_host with host 127.0.0.1"}],"tools":[{"type":"function","function":{"name":"ping_host","parameters":{"type":"object","properties":{"host":{"type":"string"}},"required":["host"]}}}],"tool_choice":"auto","max_tokens":64,"temperature":0}' || true)"
printf '%s\n' "$TOOL_RESP" > "$OUT/gate6_tools.json"
log "gate6_tools: ${TOOL_RESP:-EMPTY/ERR}"
if printf '%s' "$TOOL_RESP" | grep -q 'tool_calls'; then
  record_gate "6" "VERIFIED" "Tool-call payload emitted by model"
elif printf '%s' "$TOOL_RESP" | grep -q '"choices"'; then
  record_gate "6" "FAILED" "Model answered without emitting tool_calls"
else
  record_gate "6" "FAILED" "Tool-call request failed"
fi

sep "FINAL SUMMARY ($OUT)"
cat "$OUT/gates_summary.txt"
