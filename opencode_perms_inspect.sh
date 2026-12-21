#!/usr/bin/env bash
set -u

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/opencode_perms_${STAMP}}"
mkdir -p "$OUT"

echo "=== VERSION & HELP ===" | tee "$OUT/summary.txt"
opencode --version 2>&1 | tee -a "$OUT/version.txt"
opencode run --help 2>&1 | tee "$OUT/run_help.txt"

echo "=== FLAG / PERMISSION / TOOL SURFACE ===" | tee -a "$OUT/summary.txt"
grep -iE 'perm|allow|deny|read|edit|write|bash|tool|format|agent|mode|config|model' "$OUT/run_help.txt" | tee "$OUT/run_help_filtered.txt"

echo "=== CONFIG & ENV LOCATIONS (REDACTED) ===" | tee -a "$OUT/summary.txt"
find "$HOME/.config/opencode" "$HOME/.opencode" . -maxdepth 3 \( -iname '*opencode*.json*' -o -iname '*opencode*.toml' -o -iname '*opencode*.yaml' -o -iname '*opencode*.yml' \) 2>/dev/null | tee "$OUT/config_paths.txt"

env | grep -iE 'opencode|llm|openai|model|perm' | sed -E 's/([A-Za-z0-9_]*(KEY|TOKEN|SECRET|AUTH|PASS)[A-Za-z0-9_]*)=.*/\1=[REDACTED]/I' | tee "$OUT/env_filtered.txt"

while IFS= read -r cfg; do
  [ -f "$cfg" ] || continue
  printf '\n--- %s ---\n' "$cfg" >> "$OUT/configs_redacted.txt"
  sed -E 's/("(api_?key|token|secret|password|authorization)"[[:space:]]*:[[:space:]]*)"[^"]*"/\1"[REDACTED]"/gi' "$cfg" >> "$OUT/configs_redacted.txt"
done < "$OUT/config_paths.txt"

echo "=== EFFECTIVE READ-ONLY CHECK ===" | tee -a "$OUT/summary.txt"
if grep -qiE 'permission|allow|deny' "$OUT/configs_redacted.txt" "$OUT/run_help.txt" 2>/dev/null; then
  grep -inE 'permission|allow|deny|edit|write|bash|read' "$OUT/configs_redacted.txt" "$OUT/run_help.txt" 2>/dev/null | head -n 60 | tee "$OUT/perm_matches.txt"
else
  echo "NO_EXPLICIT_PERM_KEYS_FOUND" | tee "$OUT/perm_matches.txt"
fi

echo "Saved to $OUT"
