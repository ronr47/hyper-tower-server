#!/usr/bin/env bash
set -euo pipefail

#======================================================================================#
# [01] PHILOSOPHY & DEBT HEADER :: DEBT_STATUS=[TACTICAL] :: QWAN_BLUEPRINT_v1.2       #
#======================================================================================#
# Context: Stabilizing OpenCode v2.6.6 + llama-server (18080) with Qwen3-8B-Q4_K_M,   #
#          16384 context, single-slot (-np 1 -t 8) serialization, and explicit routing. #
#                                                                                      #
# TRUTH SENTENCE:                                                                      #
#   "One serial slot, explicit model routing, and patient completion yield deterministic #
#    truth."                                                                           #
#                                                                                      #
# NATURAL & MATHEMATICAL MIRROR:                                                       #
#   Single-server FIFO queue (M/D/1 discipline) & conserved step invariant:            #
#     S' = f(S, x) with bounded capacity |ctx| <= 16384.                               #
#                                                                                      #
# ANTI-PATTERNS OF FALSEHOOD REJECTED:                                                   #
#   1. Stale alias drift (routing small/fallback models to retired qwen2.5-coder-16k). #
#   2. Unnormalized schema sprawl (conflicting provider/model keys before canonical map). #
#   3. Premature SIGINT cancellation (killing active slot-0 generation before release).  #
#   4. Multi-slot overcommit on CPU/memory-bound weights (thrashing cache and latency).   #
#                                                                                      #
# CUNNINGHAM TECHNICAL DEBT BORROWED TODAY:                                             #
#   - [TACTICAL] Single-slot (-np 1) queue serialization trades tail latency for cache  #
#     coherency and memory safety on Dellamarie; scheduled for review under load tests.  #
#   - [TACTICAL] File-path model id (/opt/models/Qwen3-8B-Q4_K_M.gguf) on /v1/models is  #
#     mapped via opencode.json to llama/qwen3-8b rather than passing a server alias.    #
#                                                                                      #
#--------------------------------------------------------------------------------------#
# [04] BLACK BOX MODULARITY :: STEENBERG PIN-HOLE SCHEMATIC (ACYCLIC)                  #
#--------------------------------------------------------------------------------------#
#   [01] Header & Debt Ledger                                                          #
#     │                                                                                #
#     ▼                                                                                #
#   [02] Memory & Core Lists (indexed arrays + boundary constants)                       #
#     ├──▶ [03] Pin-Hole Rendering Helpers (wrap + clamp + pad + 24-bit color + meter)  #
#     │      ▲                                                                         #
#     │      │ (narrow string/number arguments only; no shared mutable state)          #
#     ▼      │                                                                         #
#   [04] Pattern & Telemetry Workers (pure formatting/computation helpers <30m rule)     #
#     │                                                                                #
#     ╠═► [05] Boundary Execution (main render entrypoint + clean exit status)           #
#======================================================================================#

#--------------------------------------------------------------------------------------#
# [02] MEMORY & CORE LISTS                                                             #
#--------------------------------------------------------------------------------------#
INNER_W=84

TRUTH_STATEMENT="One serial slot, explicit model routing, and patient completion yield deterministic truth."
TRUTH_MIRROR="M/D/1 single-slot queue + conserved step invariant: S' = f(S, x), |ctx| <= 16384."

DEBT_BORROWED=(
  "TACTICAL | -np 1 single slot serializes queued tasks | Payback: benchmark -np 2 KV budget"
  "TACTICAL | File-path /v1/models id mapped in client config | Payback: add --alias if needed"
)

PATTERN_NAMES=(
  "EXPLICIT-MODEL-PINNING"
  "SINGLE-SLOT-SERIALIZATION"
  "PATIENT-SLOT-OBSERVATION"
  "PIN-HOLE-BOUNDARY-CLAMP"
)

PATTERN_CONTEXTS=(
  "Multi-provider CLI with local llama-server on 127.0.0.1:18080"
  "8-thread local Qwen3-8B-Q4_K_M inference at ~3.2-4.2 t/s with 16384 ctx"
  "Long reasoning or multi-thousand-token tasks occupying slot 0"
  "Terminal blueprint rendering inside variable-width console panes"
)

PATTERN_TENSIONS=(
  "Stale aliases and mixed schema fields hide true backend routing"
  "Concurrent requests contend for cache and threads, degrading speed"
  "Short timeouts or Ctrl+C cancel in-flight work and leave slots busy"
  "Long strings or raw escapes break box alignment and overflow borders"
)

PATTERN_RESOLUTIONS=(
  "Bind model and small_model explicitly to llama/qwen3-8b with verified limits"
  "Keep -np 1 -t 8 and let queued tasks drain in order without thrashing"
  "Inspect journalctl/log slot release before issuing new inference requests"
  "Wrap and clamp every line inside inner width before right-padding"
)

PATTERN_QWAN=(
  "Calm certainty: every config key points to one verifiable artifact"
  "Steady cadence: predictable ~3.5 t/s flow without contention storms"
  "Stillness under load: observing completion rather than fighting the queue"
  "Frame integrity: zero overflow, high signal-to-ink, effortless scan"
)

GRAVEYARD_KILLED=(
  "Legacy qwen2.5-coder-16k small_model fallback -> Cut: stale alias caused routing mismatch"
  "Redundant package/settings/modelID/compatibility keys -> Cut: noisy pre-norm duplication"
  "Invalid opencode models llama subcommand -> Cut: replaced by opencode models + debug config"
  "Rapid retry loops during active slot generation -> Cut: amplified queue backlog"
)

LIVING_GRAVEYARD=(
  "override.conf (-np 1 -t 8) | Expires: 2027-03-01 | Executioner: latency-sla-audit"
  "Client-side model id mapping (llama/qwen3-8b) | Expires: 2027-02-01 | Executioner: server-alias-check"
  "Static telemetry snapshot bars | Expires: 2027-01-15 | Executioner: live-metrics-hook"
)

METRIC_LABELS=(
  "Cognitive Load (<7)"
  "Replaceability (<2d)"
  "Debt Ratio (<0.10)"
  "Silence Score"
)

METRIC_PCTS=(30 15 8 85)

ROSETTA_TRUTH=(
  'C     : /* invariant: slot == 0 && ctx <= 16384 */ int step(int s) { return s + 1; }'
  'Lisp  : ;; invariant: single-slot serial step => (defun step (s) (+ s 1))'
  'Bash  : # invariant: single-slot serial step => next_step=$((step + 1))'
)

#--------------------------------------------------------------------------------------#
# [03] PIN-HOLE RENDERING HELPERS                                                      #
#--------------------------------------------------------------------------------------#
repeat_str() {
  local count="$1"
  local ch="$2"
  local out=""
  local i=0
  if (( count < 0 )); then
    count=0
  fi
  while (( i < count )); do
    out+="$ch"
    i=$((i + 1))
  done
  printf "%s" "$out"
}

clamp_pad() {
  local target_w="$1"
  shift
  local raw="$*"
  local clean
  clean=$(printf "%s" "$raw" | sed -E $'s/\x1b\\[[0-9;]*m//g')
  local clipped="${clean:0:$target_w}"
  printf "%-*s" "$target_w" "$clipped"
}

wrap_lines() {
  local max_w="$1"
  shift
  local text="$*"
  local word cur="" cand
  if (( max_w < 10 )); then
    max_w=10
  fi
  set -f
  for word in $text; do
    if [[ -z "$cur" ]]; then
      cur="$word"
    else
      cand="$cur $word"
      if (( ${#cand} <= max_w )); then
        cur="$cand"
      else
        printf "%s\n" "$cur"
        cur="$word"
      fi
    fi
  done
  if [[ -n "$cur" ]]; then
    printf "%s\n" "$cur"
  fi
  set +f
}

color_24() {
  local hex="$1"
  local r=$((16#${hex:0:2}))
  local g=$((16#${hex:2:2}))
  local b=$((16#${hex:4:2}))
  printf "\033[38;2;%d;%d;%dm" "$r" "$g" "$b"
}

reset_color() {
  printf "\033[0m"
}

border_top() {
  local bar
  bar=$(repeat_str "$INNER_W" "═")
  color_24 "58a6ff"
  printf "╔%s╗\n" "$bar"
  reset_color
}

border_mid() {
  local bar
  bar=$(repeat_str "$INNER_W" "─")
  color_24 "30363d"
  printf "╠%s╣\n" "$bar"
  reset_color
}

border_bot() {
  local bar
  bar=$(repeat_str "$INNER_W" "═")
  color_24 "58a6ff"
  printf "╚%s╝\n" "$bar"
  reset_color
}

row() {
  local hex="$1"
  shift
  local body
  body=$(clamp_pad "$INNER_W" "$*")
  color_24 "58a6ff"
  printf "║"
  color_24 "$hex"
  printf "%s" "$body"
  color_24 "58a6ff"
  printf "║\n"
  reset_color
}

wrapped_block() {
  local hex="$1"
  local prefix="$2"
  local cont_pad="$3"
  shift 3
  local rest="$*"
  local pfx_len="${#prefix}"
  local pad_len="${#cont_pad}"
  local first_w=$((INNER_W - pfx_len))
  local first_line=1
  local line
  while IFS= read -r line; do
    [[ -z "$line" ]] && continue
    if (( first_line == 1 )); then
      row "$hex" "${prefix}${line}"
      first_line=0
    else
      row "$hex" "${cont_pad}${line}"
    fi
  done < <(wrap_lines "$first_w" "$rest")
}

meter_bar() {
  local pct="$1"
  local filled=$(( (pct + 5) / 10 ))
  (( filled < 0 )) && filled=0
  (( filled > 10 )) && filled=10
  local empty=$((10 - filled))
  local on_str off_str
  on_str=$(repeat_str "$filled" "█")
  off_str=$(repeat_str "$empty" "░")
  printf "%s%s %3d%%" "$on_str" "$off_str" "$pct"
}

#--------------------------------------------------------------------------------------#
# [04] PATTERN & TELEMETRY WORKERS                                                     #
#--------------------------------------------------------------------------------------#
render_manifesto() {
  row "e6edf3" "PHASE 1 :: TRUTH & DEBT  [DEBT_STATUS: TACTICAL]"
  wrapped_block "7ee787" "  TRUTH : " "          " "$TRUTH_STATEMENT"
  wrapped_block "79c0ff" "  MIRROR: " "          " "$TRUTH_MIRROR"
  local item
  for item in "${DEBT_BORROWED[@]}"; do
    wrapped_block "d29922" "  DEBT  : " "          " "$item"
    sleep 0.04
  done
}

render_patterns() {
  row "e6edf3" "PHASE 2 :: PATTERN LANGUAGE (QWAN)"
  local idx
  for idx in "${!PATTERN_NAMES[@]}"; do
    local num=$((idx + 1))
    row "ff7b72" "  [$num] ${PATTERN_NAMES[$idx]}"
    wrapped_block "8b949e" "      Ctx : " "            " "${PATTERN_CONTEXTS[$idx]}"
    wrapped_block "d29922" "      Ten : " "            " "${PATTERN_TENSIONS[$idx]}"
    wrapped_block "7ee787" "      Res : " "            " "${PATTERN_RESOLUTIONS[$idx]}"
    wrapped_block "a5d6ff" "      QWAN: " "            " "${PATTERN_QWAN[$idx]}"
    sleep 0.04
  done
}

render_graveyards() {
  row "e6edf3" "PHASE 5 & 8 :: RAMS GRAVEYARD (KILLED) & LIVING GRAVEYARD (EXPIRING)"
  local dead live
  for dead in "${GRAVEYARD_KILLED[@]}"; do
    wrapped_block "f85149" "  KILLED : " "           " "$dead"
    sleep 0.04
  done
  for live in "${LIVING_GRAVEYARD[@]}"; do
    wrapped_block "d2a8ff" "  LIVING : " "           " "$live"
    sleep 0.04
  done
}

render_metrics() {
  row "e6edf3" "PHASE 7 :: ALIVENESS & DEBT METRICS"
  local idx bar padded_lbl
  for idx in "${!METRIC_LABELS[@]}"; do
    bar=$(meter_bar "${METRIC_PCTS[$idx]}")
    padded_lbl=$(printf "%-22s" "${METRIC_LABELS[$idx]}")
    row "7ee787" "  ${padded_lbl} ${bar}"
    sleep 0.04
  done
}

render_rosetta() {
  row "e6edf3" "PHASE 9 :: POLYGLOT INVARIANCE (C / LISP / BASH)"
  local line
  for line in "${ROSETTA_TRUTH[@]}"; do
    wrapped_block "79c0ff" "  " "  " "$line"
    sleep 0.04
  done
}

#--------------------------------------------------------------------------------------#
# [05] BOUNDARY EXECUTION                                                              #
#--------------------------------------------------------------------------------------#
blueprint_main() {
  border_top
  row "58a6ff" "ARCHITECTURAL BLUEPRINT :: STEENBERG · ALEXANDER · KNUTH · RAMS · FULLER · CUNNINGHAM"
  border_mid
  render_manifesto
  border_mid
  render_patterns
  border_mid
  render_graveyards
  border_mid
  render_metrics
  border_mid
  render_rosetta
  border_bot
}

blueprint_main
