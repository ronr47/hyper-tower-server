#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"
OUT_DIR="${1:-$REPO_DIR/superpc_audit_out}"
ENV_FILE="$OUT_DIR/substrate.env"
LEDGER_FILE="$OUT_DIR/baseline_ledger.jsonl"

export AUDIT_ENV="$ENV_FILE"

sum_throttle() {
  local kind="$1" total=0 f
  for f in /sys/devices/system/cpu/cpu[0-9]*/thermal_throttle/"${kind}_throttle_count"; do
    [ -r "$f" ] || continue
    total=$((total + $(<"$f")))
  done
  printf '%s' "$total"
}

"$REPO_DIR/superpc_audit.sh" "$OUT_DIR"

core_start=$(sum_throttle core)
pkg_start=$(sum_throttle package)

arena_out="$("$REPO_DIR/throttle_wrap.sh" "$REPO_DIR/arena_watch" 128 4 100000 | tee /dev/stderr)"
ring_out="$("$REPO_DIR/throttle_wrap.sh" "$REPO_DIR/ring_pump" 1000000 | tee /dev/stderr)"
corrupt_out="$("$REPO_DIR/throttle_wrap.sh" "$REPO_DIR/ring_corrupt_check.sh" 1000 | tee /dev/stderr)"

core_end=$(sum_throttle core)
pkg_end=$(sum_throttle package)
run_delta_core=$((core_end - core_start))
run_delta_pkg=$((pkg_end - pkg_start))

git_sha="$(git -C "$REPO_DIR" rev-parse --short HEAD 2>/dev/null || echo NA)"
git_dirty=0
if ! git -C "$REPO_DIR" diff --quiet --ignore-submodules 2>/dev/null || \
   ! git -C "$REPO_DIR" diff --cached --quiet --ignore-submodules 2>/dev/null; then
  git_dirty=1
fi

ts="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
arena_mops="$(printf '%s\n' "$arena_out" | awk '/^ARENA_WATCH /{for(i=1;i<=NF;i++) if($i~/^mops=/){sub(/^mops=/,"",$i);print $i}}' | tail -n 1)"
arena_p99_ns="$(printf '%s\n' "$arena_out" | awk '/^ARENA_WATCH /{for(i=1;i<=NF;i++) if($i~/^p99_touch_ns=/){sub(/^p99_touch_ns=/,"",$i);print $i}}' | tail -n 1)"
ring_mfps="$(printf '%s\n' "$ring_out" | awk '/^RING_PUMP role=producer /{for(i=1;i<=NF;i++) if($i~/^mfps=/){sub(/^mfps=/,"",$i);print $i}}' | tail -n 1)"
corrupt_status="$(printf '%s\n' "$corrupt_out" | awk '/^\[RING_CORRUPT_TEST\] /{for(i=1;i<=NF;i++) if($i~/^status=/){sub(/^status=/,"",$i);print $i}}' | tail -n 1)"

printf '{"ts":"%s","git_sha":"%s","dirty":%d,"arena_mops":%s,"arena_p99_ns":%s,"ring_mfps":%s,"delta_core":%d,"delta_pkg":%d,"corrupt_test":"%s"}\n' \
  "$ts" "$git_sha" "$git_dirty" \
  "${arena_mops:-null}" "${arena_p99_ns:-null}" "${ring_mfps:-null}" \
  "$run_delta_core" "$run_delta_pkg" "${corrupt_status:-FAIL}" >> "$LEDGER_FILE"

echo "[BASELINE_SUMMARY] ledger=${LEDGER_FILE} sha=${git_sha} dirty=${git_dirty} delta_core=${run_delta_core} delta_pkg=${run_delta_pkg} corrupt=${corrupt_status:-FAIL}"
