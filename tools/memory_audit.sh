#!/usr/bin/env bash
set -euo pipefail
echo "=== MEMORY AUDIT // $(hostname) ==="
free -h
zramctl 2>/dev/null || true
cat /proc/pressure/memory 2>/dev/null || true
grep -E "MemTotal|MemFree|MemAvailable|Buffers|Cached|SwapCached|SReclaimable|SUnreclaim" /proc/meminfo
