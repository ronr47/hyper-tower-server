#!/usr/bin/env bash
# Reproducible local-LLM benchmark for `ht ai` defaults.
#
# For each model and each device (CPU only, then all layers on the GPU) it records:
#   pp  prompt processing, tokens/s   (llama-bench -p 512)
#   tg  generation, tokens/s          (llama-bench -n 128)
#   rss peak resident memory of the process, MiB  (/usr/bin/time %M)
#   gpu peak GPU memory held by the process, MiB  (drm-total-<region> in /proc/PID/fdinfo)
#
# Usage: llm_bench.sh [model.gguf ...]
# Env:   LLAMA_BIN  directory holding llama-bench (default: ~/src/ai/llama.cpp/build-vulkan/bin)
#        REPS       repetitions per test (default 3)
set -euo pipefail

LLAMA_BIN=${LLAMA_BIN:-$HOME/src/ai/llama.cpp/build-vulkan/bin}
REPS=${REPS:-3}
BENCH=$LLAMA_BIN/llama-bench
[ -x "$BENCH" ] || { echo "error: $BENCH not found (set LLAMA_BIN)" >&2; exit 2; }
command -v /usr/bin/time >/dev/null || { echo "error: /usr/bin/time is required" >&2; exit 2; }
[ "$#" -gt 0 ] || { echo "usage: $0 model.gguf [model.gguf ...]" >&2; exit 2; }

work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT

# Highest total of drm-total-* (KiB) seen across the process's DRM file descriptors.
sample_gpu() {
    local pid=$1 peak=0 now
    while kill -0 "$pid" 2>/dev/null; do
        # Memory regions only (system, gtt, stolen, vramN); drm-total-cycles-* are counters.
        now=$(cat /proc/"$pid"/fdinfo/* 2>/dev/null |
            awk '$1 ~ /^drm-total-(system|gtt|stolen|vram[0-9]*):$/ {v=$2; if ($3=="MiB") v*=1024; else if ($3=="GiB") v*=1048576; else if ($3!="KiB") v/=1024; s+=v} END {printf "%d\n", s}')
        [ "$now" -gt "$peak" ] && peak=$now
        sleep 0.2
    done
    echo $((peak / 1024))
}

echo "# llm_bench $(date -Iseconds) host=$(uname -r) reps=$REPS"
echo "# llama.cpp: $("$BENCH" --version 2>&1 | grep '^version')"
printf '%-40s %-6s %10s %10s %8s %8s\n' model device pp512_t/s tg128_t/s rss_MiB gpu_MiB

for model in "$@"; do
    [ -r "$model" ] || { echo "error: cannot read $model" >&2; exit 2; }
    # "-dev none" keeps the CPU run off the GPU entirely; -ngl 0 alone still offloads big batches.
    for device in cpu vulkan; do
        if [ "$device" = cpu ]; then placement=(-dev none -ngl 0); else placement=(-dev Vulkan0 -ngl 99); fi
        /usr/bin/time -f '%M' -o "$work/rss" \
            "$BENCH" -m "$model" "${placement[@]}" -p 512 -n 128 -r "$REPS" -o json >"$work/out.json" 2>"$work/err" &
        pid=$!
        # The traced child is llama-bench itself, one level below time.
        sleep 0.5
        child=$(pgrep -P "$pid" -n || echo "$pid")
        gpu=$(sample_gpu "$child")
        wait "$pid" || { echo "error: llama-bench failed on $model ($device):" >&2; tail -5 "$work/err" >&2; exit 1; }
        read -r pp tg < <(python3 -I -c '
import json, sys
rows = json.load(open(sys.argv[1]))
pp = next(r["avg_ts"] for r in rows if r["n_prompt"] > 0)
tg = next(r["avg_ts"] for r in rows if r["n_gen"] > 0)
print("%.1f %.1f" % (pp, tg))
' "$work/out.json")
        rss=$(( $(cat "$work/rss") / 1024 ))
        printf '%-40s %-6s %10s %10s %8s %8s\n' "$(basename "$model")" "$device" "$pp" "$tg" "$rss" "$gpu"
    done
done
