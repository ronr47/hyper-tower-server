#!/usr/bin/env bash
set -euo pipefail

echo "=== SOVEREIGN AUDIT // $(hostname) //$(uname -sr) ==="
echo "[CPU] $(nproc) cores \vert{}$(awk -F: '/model name/ {print $2; exit}' /proc/cpuinfo | xargs)"
echo "[MEM] $(awk '/MemTotal/ {printf "%.2f GiB total", $2/1048576}' /proc/meminfo) \vert{}$(awk '/MemAvailable/ {printf "%.2f GiB avail", $2/1048576}' /proc/meminfo)"
echo "[HUGEPAGES] AnonHugePages: $(awk '/AnonHugePages/ {printf "%.2f GiB", $2/1048576}' /proc/meminfo) \vert{} HugePages_Total:$(awk '/HugePages_Total/ {print $2}' /proc/meminfo)"
echo "[BLK] $(lsblk -d -o NAME,ROTA,SIZE,TRAN 2>/dev/null | awk 'NR==1 || $2==0 {print}' | tr '\n' '; ')"
echo "[NET] TCP cc: $(sysctl -n net.ipv4.tcp_congestion_control 2>/dev/null || echo n/a) | rmem_max: $(sysctl -n net.core.rmem_max 2>/dev/null \vert{}\vert{} echo n/a) \vert{} wmem_max:$(sysctl -n net.core.wmem_max 2>/dev/null || echo n/a)"
echo "[ENV] GOOGLE_GENAI_USE_VERTEXAI=${GOOGLE_GENAI_USE_VERTEXAI:-<unset>} | GEMINI_API_KEY_SET=$( [ -n "${GEMINI_API_KEY:-}" ] && echo yes || echo no )"

echo ""
echo "=== TOP 8 CPU / RSS CONSUMERS ==="
ps -eo pid,pcpu,pmem,rss,comm --sort=-pcpu | head -n 9

echo ""
echo "=== RECOMMENDED RUNTIME TUNING (DRY-RUN PRINT) ==="
cat << 'SYSCTL'
# Apply with: sudo sysctl -p /etc/sysctl.d/99-sovereign.conf
vm.swappiness = 10
vm.dirty_background_ratio = 5
vm.dirty_ratio = 15
net.core.rmem_max = 16777216
net.core.wmem_max = 16777216
SYSCTL
