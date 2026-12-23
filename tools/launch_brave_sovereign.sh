#!/usr/bin/env bash
set -euo pipefail

REPO="${VXNQR_REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
PROFILE_DIR="${VXNQR_BRAVE_PROFILE:-$HOME/.config/vxnqr-brave-ai-profile}"

# Build the exact environment Brave will run in, then gate inside it, so the
# admission check (EGRESS_CONTROL) verifies what is actually launched.
unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy || true
export NO_PROXY="*" no_proxy="*"

mkdir -p "$PROFILE_DIR"
chmod 0700 "$PROFILE_DIR"

# Refuse to launch the AI browser profile unless the local LLM gate passes.
if ! python3 "$REPO/tools/vxnqr_gate.py" --plain --repo "$REPO" \
  --check-inference-admission --admission-profile-dir "$PROFILE_DIR"; then
  echo "ERR: VXNQR gate failed; not launching Brave (see FAIL lines above)" >&2
  exit 1
fi

BRAVE_BIN="${VXNQR_BRAVE_BIN:-$(command -v brave-browser || command -v brave-browser-stable || command -v brave || true)}"
if [ -z "$BRAVE_BIN" ] || [ ! -x "$BRAVE_BIN" ]; then
  echo "ERR: Brave not found (tried brave-browser, brave-browser-stable, brave; or set VXNQR_BRAVE_BIN)" >&2
  exit 1
fi

exec "$BRAVE_BIN" \
  --user-data-dir="$PROFILE_DIR" \
  --no-first-run \
  "$@"
