#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-./superpc_audit_out}"
mkdir -p "$OUT_DIR"

echo "[AUDIT] timestamp=$(date -u +%Y-%m-%dT%H:%M:%SZ) host=$(hostname) kernel=$(uname -r)"
echo "[CPU] $(nproc) logical cores | $(lscpu 2>/dev/null | awk -F: '/Model name/{print $2; exit}' | xargs || true)"
echo "[MEM] $(awk '/MemTotal|MemAvailable|HugePages_Total|Hugepagesize/{printf "%s=%s ", $1, $2}' /proc/meminfo)"

if command -v sysctl >/dev/null 2>&1; then
  echo "[SYSCTL] vm.swappiness=$(sysctl -n vm.swappiness 2>/dev/null || echo NA) vm.max_map_count=$(sysctl -n vm.max_map_count 2>/dev/null || echo NA)"
fi

echo "[GOVERNORS]"
for g in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
  [ -r "$g" ] && printf '%s:%s\n' "${g%/cpufreq/scaling_governor}" "$(cat "$g")"
done | sort -u | head -n 16

echo "[STORAGE]"
if command -v lsblk >/dev/null 2>&1; then
  lsblk -dn -o NAME,ROTA,SIZE,MOUNTPOINT 2>/dev/null || true
fi
for d in /sys/block/*; do
  [ -e "$d" ] || continue
  dev="${d##*/}"
  case "$dev" in loop*|ram*|fd*) continue ;; esac
  rota=$(cat "$d/queue/rotational" 2>/dev/null || echo "?")
  sectors=$(cat "$d/size" 2>/dev/null || echo "0")
  awk -v dev="$dev" -v rota="$rota" -v s="$sectors" \
      'BEGIN {printf "sysfs %s rota=%s gib=%.1f\n", dev, rota, (s*512)/1073741824}'
done

read -r _ u1 n1 s1 i1 w1 irq1 sirq1 st1 _ < /proc/stat
sleep 0.25
read -r _ u2 n2 s2 i2 w2 irq2 sirq2 st2 _ < /proc/stat
read -r cpu_busy cpu_iowait < <(awk -v u=$((u2-u1)) -v n=$((n2-n1)) -v s=$((s2-s1)) -v i=$((i2-i1)) \
    -v w=$((w2-w1)) -v irq=$((irq2-irq1)) -v sirq=$((sirq2-sirq1)) -v st=$((st2-st1)) '
  BEGIN {
    tot = u+n+s+i+w+irq+sirq+st
    if (tot <= 0) { print "0.0 0.0"; exit }
    printf "%.1f %.1f\n", ((tot-i-w)/tot)*100, (w/tot)*100
  }')
echo "[CPU_DELTA] busy_pct=${cpu_busy} iowait_pct=${cpu_iowait}"

core_thr=0; pkg_thr=0
for f in /sys/devices/system/cpu/cpu[0-9]*/thermal_throttle/core_throttle_count; do
  [ -r "$f" ] && core_thr=$((core_thr + $(<"$f")))
done
for f in /sys/devices/system/cpu/cpu[0-9]*/thermal_throttle/package_throttle_count; do
  [ -r "$f" ] && pkg_thr=$((pkg_thr + $(<"$f")))
done
echo "[THROTTLE] core_count=${core_thr} package_count=${pkg_thr}"
for z in /sys/class/thermal/thermal_zone*; do
  [ -r "$z/temp" ] || continue
  awk -v t="$(<"$z/type")" -v mc="$(<"$z/temp")" 'BEGIN {printf "zone %s=%.1fC\n", t, mc/1000}'
done | head -n 8

echo "[HEAVY_DAEMONS]"
ps -eo pid,pcpu,pmem,comm --sort=-pcpu | head -n 12

{
  echo "KERNEL=$(uname -sr)"
  echo "NPROC=$(nproc)"
  echo "MEM_TOTAL_KB=$(awk '/MemTotal/{print $2}' /proc/meminfo)"
  echo "PAGE_SIZE=$(getconf PAGESIZE)"
  echo "CPU_BUSY_PCT=${cpu_busy}"
  echo "CPU_IOWAIT_PCT=${cpu_iowait}"
  echo "CORE_THROTTLE_COUNT=${core_thr}"
  echo "PKG_THROTTLE_COUNT=${pkg_thr}"
} > "$OUT_DIR/substrate.env"
echo "[AUDIT] wrote $OUT_DIR/substrate.env"
