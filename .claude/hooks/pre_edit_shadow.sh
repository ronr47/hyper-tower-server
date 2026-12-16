#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="/home/ron/src/linum/hyper-tower-server"
cd "$REPO_ROOT"

snap="$(git stash create 2>/dev/null || true)"
ts="$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p .ht-agent
printf '%s\tclaude_pre_edit\tsnap=%s\n' "$ts" "${snap:-clean}" >> .ht-agent/claude_audit.log
