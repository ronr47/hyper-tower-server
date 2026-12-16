#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="/home/ron/src/linum/hyper-tower-server"
cd "$REPO_ROOT"

mkdir -p .ht-agent
log_file=".ht-agent/claude_audit.log"

log_event() {
    local status="$1"
    local detail="$2"
    local ts
    ts="$(date -u +%Y%m%dT%H%M%SZ)"
    printf '%s\tclaude_post_edit_clippy\t%s\t%s\n' "$ts" "$status" "$detail" >> "$log_file"
}

payload="$(cat || true)"
if [[ -z "${payload// }" ]]; then
    log_event "skip" "empty_stdin"
    exit 0
fi

summary="$(
    printf '%s' "$payload" | python3 -c '
import json, sys

try:
    data = json.load(sys.stdin)
except Exception:
    print("no\tinvalid_json")
    sys.exit(0)

ti = data.get("tool_input") or {}
paths = []

fp = ti.get("file_path")
if isinstance(fp, str) and fp:
    paths.append(fp)

edits = ti.get("edits")
if isinstance(edits, list):
    for item in edits:
        if isinstance(item, dict):
            efp = item.get("file_path")
            if isinstance(efp, str) and efp:
                paths.append(efp)

rust_targets = (".rs", "Cargo.toml")
matched = [p for p in paths if p.endswith(rust_targets)]
if matched:
    print("yes\t" + ",".join(matched))
else:
    joined = ",".join(paths) if paths else "no_path"
    print("no\t" + joined)
'
)"

should_lint="${summary%%	*}"
detail="${summary#*	}"

if [[ "$should_lint" != "yes" ]]; then
    log_event "skip" "$detail"
    exit 0
fi

set +e
cargo clippy --manifest-path ht-agent/Cargo.toml --all-targets -- -D warnings
rc_agent=$?
cargo clippy --manifest-path ht-qbuild/Cargo.toml --all-targets -- -D warnings
rc_qbuild=$?
set -e

if [[ "$rc_agent" -eq 0 && "$rc_qbuild" -eq 0 ]]; then
    log_event "pass" "targets=$detail"
    exit 0
fi

log_event "fail" "targets=$detail ht-agent=$rc_agent ht-qbuild=$rc_qbuild"
if [[ "$rc_agent" -ne 0 ]]; then
    exit "$rc_agent"
fi
exit "$rc_qbuild"
