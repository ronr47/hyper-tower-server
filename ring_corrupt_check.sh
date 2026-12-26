#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" && pwd)"
RING_BIN="${RING_BIN:-$SCRIPT_DIR/ring_pump}"
ENV_FILE="${AUDIT_ENV:-$SCRIPT_DIR/superpc_audit_out/substrate.env}"
FRAMES="${1:-1000}"

mkdir -p "$(dirname "$ENV_FILE")"

upsert_env() {
  local key="$1" val="$2" file="$3" tmp
  tmp="${file}.tmp.$$"
  touch "$file"
  awk -v k="$key" -v v="$val" '
    BEGIN { found = 0 }
    $0 ~ ("^" k "=") { print k "=" v; found = 1; next }
    { print }
    END { if (!found) print k "=" v }
  ' "$file" > "$tmp"
  mv "$tmp" "$file"
}

set +e
out="$("$RING_BIN" "$FRAMES" --corrupt-test 2>&1)"
rc=$?
set -e

status="FAIL"
if [ "$rc" -ne 0 ] && printf '%s\n' "$out" | grep -q 'match=0'; then
  status="PASS"
fi

upsert_env "RING_CORRUPT_TEST" "$status" "$ENV_FILE"
upsert_env "RING_CORRUPT_RC" "$rc" "$ENV_FILE"

printf '%s\n' "$out"
echo "[RING_CORRUPT_TEST] status=${status} rc=${rc} env=${ENV_FILE}"
[ "$status" = "PASS" ]
