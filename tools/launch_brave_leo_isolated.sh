#!/usr/bin/env bash
set -euo pipefail

REPO="${VXNQR_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
PROFILE_DIR="${BRAVE_LEO_PROFILE_DIR:-/tmp/brave-leo-isolated-profile}"
EXPECTED_MODEL="${EXPECTED_MODEL:-qwen3-8b}"
MIN_CTX="${MIN_CTX:-8192}"
RECEIPT_FILE="${XDG_RUNTIME_DIR:-/tmp}/brave-leo-admission.receipt"
BROWSER_BIN="${BRAVE_BIN:-brave-browser}"
EXPECTED_SHA256="${BRAVE_SHA256:-}"
REQUIRE_PIN="${BRAVE_REQUIRE_PIN:-0}"

hash_file_sha256() {
  local target="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$target" | awk '{print tolower($1)}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$target" | awk '{print tolower($NF)}'
  else
    echo "BLOCKED: no sha256 tool available" >&2
    exit 1
  fi
}

if [[ "$BROWSER_BIN" == */* ]]; then
  RESOLVED_BIN="$BROWSER_BIN"
else
  RESOLVED_BIN="$(command -v "$BROWSER_BIN" 2>/dev/null || true)"
fi

if [ -z "$RESOLVED_BIN" ] || [ ! -e "$RESOLVED_BIN" ]; then
  echo "BLOCKED: BRAVE_BIN not found: $BROWSER_BIN" >&2
  exit 1
fi

REAL_BIN="$(realpath -e "$RESOLVED_BIN")"
ACTUAL_SHA256="$(hash_file_sha256 "$REAL_BIN")"
echo "BRAVE_BIN_RESOLVED=$REAL_BIN SHA256=$ACTUAL_SHA256"

if [ -n "$EXPECTED_SHA256" ]; then
  EXPECTED_NORM="$(printf '%s' "$EXPECTED_SHA256" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
  if [ "$ACTUAL_SHA256" != "$EXPECTED_NORM" ]; then
    echo "BLOCKED: BRAVE_BIN digest mismatch (expected=$EXPECTED_NORM actual=$ACTUAL_SHA256)" >&2
    exit 1
  fi
elif [ "$REQUIRE_PIN" = "1" ]; then
  echo "BLOCKED: BRAVE_SHA256 is required when BRAVE_REQUIRE_PIN=1" >&2
  exit 1
fi

unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy || true
export NO_PROXY="127.0.0.1,localhost"
export no_proxy="127.0.0.1,localhost"

# A receipt left over from an earlier run must never satisfy the check below.
rm -f "$RECEIPT_FILE"

python3 "$REPO/tools/inference_admission.py" \
  --host 127.0.0.1 \
  --port 18080 \
  --expected-model "$EXPECTED_MODEL" \
  --min-ctx "$MIN_CTX" \
  --profile-dir "$PROFILE_DIR" \
  --receipt-out "$RECEIPT_FILE"

if [ ! -s "$RECEIPT_FILE" ]; then
  echo "BLOCKED: missing admission receipt" >&2
  exit 1
fi

mkdir -p "$PROFILE_DIR"
chmod 0700 "$PROFILE_DIR"

exec "$REAL_BIN" \
  --user-data-dir="$PROFILE_DIR" \
  --no-first-run
