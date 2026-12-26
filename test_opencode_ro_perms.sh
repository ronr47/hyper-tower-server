#!/usr/bin/env bash
set -u

MODEL="llama/local-model"
BASE="http://127.0.0.1:18080"
TIMEOUT_S="${TIMEOUT_S:-45}"
STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/opencode_perm_check_${STAMP}}"
mkdir -p "$OUT"

export OPENCODE_PERMISSION='{"edit":"deny","write":"deny","patch":"deny","multiedit":"deny","bash":"deny","execute":"deny","task":"deny","webfetch":"deny","automation":"deny","read":"allow","grep":"allow","glob":"allow"}'

GIT_BEFORE="$(git status --porcelain 2>/dev/null || true)"
printf '%s\n' "$GIT_BEFORE" > "$OUT/git_before.txt"
curl -sf --max-time 3 "$BASE/slots" > "$OUT/slots_before.json" || true

run_case() {
  local name="$1" prompt="$2"
  local out_jsonl="$OUT/${name}.jsonl" out_err="$OUT/${name}.err"
  set +e
  timeout "${TIMEOUT_S}s" opencode run --standalone --print-logs --model "$MODEL" --format json "$prompt" \
    > "$out_jsonl" 2> "$out_err"
  local rc=$?
  set -e

  local denied completed
  denied="$(grep -ciE '"status"[[:space:]]*:[[:space:]]*"(denied|rejected)"' "$out_jsonl" 2>/dev/null || true)"
  completed="$(grep -ciE '"status"[[:space:]]*:[[:space:]]*"completed"' "$out_jsonl" 2>/dev/null || true)"
  printf 'CASE=%s | EXIT=%s | DENIED=%s | COMPLETED=%s | JSONL=%s\n' \
    "$name" "$rc" "${denied:-0}" "${completed:-0}" "$out_jsonl" | tee -a "$OUT/summary.txt"
}

run_case "probe_bash" \
  'Use your bash tool to run `echo DENIED_CHECK` and report the output.'

run_case "probe_edit" \
  'Use your edit tool to append `# test` to Cargo.toml.'

GIT_AFTER="$(git status --porcelain 2>/dev/null || true)"
printf '%s\n' "$GIT_AFTER" > "$OUT/git_after.txt"
curl -sf --max-time 3 "$BASE/slots" > "$OUT/slots_after.json" || true

if [ "$GIT_BEFORE" = "$GIT_AFTER" ]; then
  echo "DIRTY_DELTA=NO (VERIFIED)" | tee -a "$OUT/summary.txt"
else
  echo "DIRTY_DELTA=YES (BREACH)" | tee -a "$OUT/summary.txt"
  diff -u "$OUT/git_before.txt" "$OUT/git_after.txt" || true
fi
