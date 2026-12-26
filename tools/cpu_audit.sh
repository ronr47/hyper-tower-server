#!/usr/bin/env bash
set -euo pipefail
echo "=== CPU AUDIT // $(hostname) ==="
lscpu | grep -E "Model name|CPU\(s\)|Core|Thread|NUMA|MHz" || true
for p in /sys/devices/system/cpu/cpufreq/policy*; do
  [ -d "$p" ] || continue
  echo "$(basename "$p"): driver=$(cat "$p/scaling_driver" 2>/dev/null || echo n/a) gov=$(cat "$p/scaling_governor" 2>/dev/null || echo n/a) cur_khz=$(cat "$p/scaling_cur_freq" 2>/dev/null || echo n/a)"
done
cat /proc/pressure/cpu 2>/dev/null || true
