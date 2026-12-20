#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENV_FILE="${AUDIT_ENV:-$SCRIPT_DIR/superpc_audit_out/substrate.env}"
mkdir -p "$(dirname "$ENV_FILE")"

sum_throttle() {
  local kind="$1" total=0 f
  for f in /sys/devices/system/cpu/cpu[0-9]*/thermal_throttle/"${kind}_throttle_count"; do
    [ -r "$f" ] || continue
    total=$((total + $(<"$f")))
  done
  printf '%s' "$total"
}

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

[ "$#" -gt 0 ] || { echo "usage: $0 <command> [args...]" >&2; exit 2; }

core_before=$(sum_throttle core)
pkg_before=$(sum_throttle package)

set +e
"$@"
rc=$?
set -e

core_after=$(sum_throttle core)
pkg_after=$(sum_throttle package)

delta_core=$((core_after - core_before))
delta_pkg=$((pkg_after - pkg_before))

upsert_env "CORE_THROTTLE_COUNT" "$core_after" "$ENV_FILE"
upsert_env "PKG_THROTTLE_COUNT" "$pkg_after" "$ENV_FILE"
upsert_env "DELTA_CORE_THROTTLE" "$delta_core" "$ENV_FILE"
upsert_env "DELTA_PKG_THROTTLE" "$delta_pkg" "$ENV_FILE"

echo "[THROTTLE_DELTA] rc=${rc} delta_core=${delta_core} delta_pkg=${delta_pkg} (core=${core_after} pkg=${pkg_after})"
exit "$rc"
