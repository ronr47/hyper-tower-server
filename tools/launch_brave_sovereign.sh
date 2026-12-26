#!/usr/bin/env bash
set -euo pipefail

REPO="/home/ron/src/linum/hyper-tower-server"
PROFILE_DIR="${VXNQR_BRAVE_PROFILE:-$HOME/.config/vxnqr-brave-ai-profile}"
NO_PROXY_VAL="*"

python3 "$REPO/tools/vxnqr_gate.py" --plain

BRAVE_BIN="$(command -v brave-browser || command -v brave-browser-stable || true)"
if [ -z "$BRAVE_BIN" ]; then
  echo "ERR: brave-browser not found in PATH" >&2
  exit 1
fi

mkdir -p "$PROFILE_DIR"
exec env \
  HTTP_PROXY="" HTTPS_PROXY="" ALL_PROXY="" \
  http_proxy="" https_proxy="" all_proxy="" \
  NO_PROXY="$NO_PROXY_VAL" no_proxy="$NO_PROXY_VAL" \
  "$BRAVE_BIN" \
  --user-data-dir="$PROFILE_DIR" \
  --no-first-run \
  "$@"
