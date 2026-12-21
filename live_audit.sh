#!/usr/bin/env bash
set -u

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/live_audit_${STAMP}}"
mkdir -p "$OUT"

{
  echo "=== TIMESTAMP ==="
  date -Is
  echo "=== GIT STATUS (PRIMARY) ==="
  git status --porcelain 2>&1 || true
  echo "=== WORKTREES ==="
  git worktree list 2>&1 || true

  echo "=== TOOL SYNTAX & PRESENCE ==="
  for f in check_grounding.sh sforge-loop opencode_perms_inspect.sh test_opencode_ro_perms.sh; do
    if [ -x "$f" ]; then
      bash -n "$f" 2>&1 && echo "SYNTAX_OK: $f" || echo "SYNTAX_FAIL: $f"
    elif [ -f "$f" ]; then
      echo "NOT_EXEC: $f"
    else
      echo "MISSING: $f"
    fi
  done

  echo "=== OPENCODE CONFIG PERMISSION BLOCK ==="
  CFG="$HOME/.config/opencode/opencode.json"
  if [ -f "$CFG" ]; then
    python3 - "$CFG" << 'PY' 2>&1 || true
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
print("top_level_permission:", json.dumps(d.get("permission")))
agents = d.get("agents") or {}
print("agent_permissions:", json.dumps({k: v.get("permission") for k, v in agents.items() if isinstance(v, dict)}))
PY
  else
    echo "MISSING_CONFIG: $CFG"
  fi

  echo "=== LLAMA-SERVER (127.0.0.1:18080) ==="
  pgrep -af '[l]lama-server' 2>&1 || echo "NO_LLAMA_SERVER_PROC"
  curl -sf --max-time 3 http://127.0.0.1:18080/health || echo "HEALTH_UNREACHABLE"
  curl -sf --max-time 3 http://127.0.0.1:18080/slots || echo "SLOTS_UNREACHABLE"

  echo "=== SCRATCH & RECEIPTS ==="
  ls -la /tmp/sforge_scratch_* 2>&1 || echo "NO_SCRATCH_DIRS"
  if [ -f "$HOME/Desktop/sforge_dryrun_receipts.jsonl" ]; then
    tail -n 5 "$HOME/Desktop/sforge_dryrun_receipts.jsonl"
  else
    echo "NO_RECEIPTS_FILE"
  fi

  echo "=== LATEST PERM PROBE SIGNALS ==="
  ls -dt "$HOME"/Desktop/opencode_perm_check_* 2>/dev/null | head -n 1 | xargs -r -I{} grep -oE '"tool"[[:space:]]*:[[:space:]]*"[^"]+"|"status"[[:space:]]*:[[:space:]]*"[^"]+"' "{}"/probe_*.jsonl 2>&1 || true
} | tee "$OUT/audit.txt"

echo "SAVED: $OUT/audit.txt"
