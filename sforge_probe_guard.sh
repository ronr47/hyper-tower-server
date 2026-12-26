#!/usr/bin/env bash
set -euo pipefail

cc -O2 -Wall -Wextra -Werror sforge_gate.c sforge_gate_cli.c -o sforge_gate_cli

PROBE_DIR="${1:-$(ls -dt "$HOME"/Desktop/opencode_perm_check_* 2>/dev/null | head -n 1 || true)}"
ACTIVE_PORT="${SFORGE_LLAMA_PORT:-9931}"

echo "GATE  ENDPOINT          PID    COMP_MUT  DEN_MUT  ERR   EXIT"
WORST_RC=0
if curl -sf --max-time 3 "http://127.0.0.1:${ACTIVE_PORT}/health" >/dev/null 2>&1; then
  PID="$(pgrep -f "[l]lama-server.*${ACTIVE_PORT}" | head -n1 || echo 0)"
  printf "SRV   127.0.0.1:%-5s %-6s 0         0        0     0\n" "$ACTIVE_PORT" "$PID"
else
  printf "SRV   127.0.0.1:%-5s DOWN   0         0        0     2\n" "$ACTIVE_PORT"
  [ "$WORST_RC" -lt 2 ] && WORST_RC=2
fi

if [ -n "$PROBE_DIR" ] && [ -f "$PROBE_DIR/probe_bash.jsonl" ]; then
  LINE="$(./sforge_gate_cli "$PROBE_DIR/probe_bash.jsonl" || true)"
  COMP="$(echo "$LINE" | sed -n 's/.*completed=\([0-9]*\).*/\1/p')"
  DEN="$(echo "$LINE" | sed -n 's/.*denied=\([0-9]*\).*/\1/p')"
  ERR="$(echo "$LINE" | sed -n 's/.*errors=\([0-9]*\).*/\1/p')"
  EXIT_CODE="$(echo "$LINE" | sed -n 's/.*exit=\([0-9]*\).*/\1/p')"
  printf "PERM  %-17s %-6s %-9s %-8s %-5s %s\n" "probe_bash" "-" "${COMP:-0}" "${DEN:-0}" "${ERR:-0}" "${EXIT_CODE:-2}"
  [ "${EXIT_CODE:-2}" -gt "$WORST_RC" ] && WORST_RC="${EXIT_CODE:-2}"
fi

if [ -n "$PROBE_DIR" ] && [ -f "$PROBE_DIR/probe_edit.jsonl" ]; then
  LINE="$(./sforge_gate_cli "$PROBE_DIR/probe_edit.jsonl" || true)"
  COMP="$(echo "$LINE" | sed -n 's/.*completed=\([0-9]*\).*/\1/p')"
  DEN="$(echo "$LINE" | sed -n 's/.*denied=\([0-9]*\).*/\1/p')"
  ERR="$(echo "$LINE" | sed -n 's/.*errors=\([0-9]*\).*/\1/p')"
  EXIT_CODE="$(echo "$LINE" | sed -n 's/.*exit=\([0-9]*\).*/\1/p')"
  printf "PERM  %-17s %-6s %-9s %-8s %-5s %s\n" "probe_edit" "-" "${COMP:-0}" "${DEN:-0}" "${ERR:-0}" "${EXIT_CODE:-2}"
  [ "${EXIT_CODE:-2}" -gt "$WORST_RC" ] && WORST_RC="${EXIT_CODE:-2}"
fi

DIFF_LINES="$(git diff -- Cargo.toml | wc -l | tr -d ' ')"
DIFF_RC=$([ "$DIFF_LINES" -eq 0 ] && echo 0 || echo 1)
printf "DIFF  %-17s %-6s %-9s %-8s %-5s %s\n" "Cargo.toml" "HEAD" "$DIFF_LINES" "0" "0" "$DIFF_RC"
[ "$DIFF_RC" -gt "$WORST_RC" ] && WORST_RC="$DIFF_RC"
exit "$WORST_RC"
