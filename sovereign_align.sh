#!/usr/bin/env bash
set -euo pipefail

mkdir -p bin

echo "[*] LINUM SUBSTRATE // HARDWARE ALIGNMENT & AUDIT"
CORES=$(nproc)
RAM_KB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)
RAM_GB=$((RAM_KB / 1024 / 1024))
L1D=$(getconf LEVEL1_DCACHE_LINESIZE 2>/dev/null || echo 64)

echo "[+] Topology: ${CORES} Logical Cores | ${RAM_GB} GB Physical RAM | L1d Line: ${L1D}B"

# Audit CPU Governors
GOVS=$(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor 2>/dev/null | sort -u | tr '\n' ' ' || echo "fixed-clock")
echo "[+] CPU Governors: ${GOVS}"
if [[ "$GOVS" != *"performance"* && "$GOVS" != "fixed-clock" ]]; then
    echo "[!] Non-performance governor detected. Run with sudo to lock performance:"
    echo "    echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor"
fi

# Audit Transparent HugePages & VM Dirty Ratios
THP=$(cat /sys/kernel/mm/transparent_hugepage/enabled 2>/dev/null | grep -o '\[.*\]' || echo "[unknown]")
SWAPPINESS=$(cat /proc/sys/vm/swappiness)
echo "[+] THP: ${THP} | Swappiness: ${SWAPPINESS}"

# Raise soft descriptor ceiling for lock-free rings
ulimit -n 65536 2>/dev/null || true
echo "[+] Open File Limit aligned: $(ulimit -n)"

# Verify compiler & toolchain
if ! command -v gcc >/dev/null 2>&1; then
    echo "[!] ERROR: gcc not found." >&2
    exit 1
fi
echo "[+] Compiler Ready: $(gcc --version | head -n1)"
