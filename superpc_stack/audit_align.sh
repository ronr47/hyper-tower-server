#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-/tmp/superpc_audit}"
mkdir -p "$OUT_DIR"

echo "[AUDIT] Host identity & kernel"
uname -srmo
nproc
free -h 2>/dev/null || true

echo "[AUDIT] Compiler & assembler toolchain"
for tool in cc gcc nasm ld python3; do
    if command -v "$tool" >/dev/null 2>&1; then
        printf "  %-10s -> %s\n" "$tool" "$(command -v "$tool")"
    else
        printf "  %-10s -> MISSING\n" "$tool"
    fi
done

echo "[AUDIT] Block devices & NVMe/SATA controllers"
if [ -d /sys/block ]; then
    ls -1 /sys/block | sed 's/^/  dev: /'
fi

echo "[AUDIT] CPU cache & NUMA topology"
if [ -d /sys/devices/system/cpu/cpu0/cache ]; then
    for idx in /sys/devices/system/cpu/cpu0/cache/index*; do
        [ -d "$idx" ] || continue
        level=$(cat "$idx/level" 2>/dev/null || echo "?")
        ctype=$(cat "$idx/type" 2>/dev/null || echo "?")
        csize=$(cat "$idx/size" 2>/dev/null || echo "?")
        printf "  L%s %-12s size=%s\n" "$level" "$ctype" "$csize"
    done
fi

echo "[ALIGN] Environment profile exported to ${OUT_DIR}/env_align.sh"
cat << ENV > "${OUT_DIR}/env_align.sh"
export SUPERPC_CORES="$(nproc)"
export SUPERPC_ALIGN=64
export SUPERPC_PAGE_BYTES=4096
export SUPERPC_SO_PATH="${OUT_DIR}/libarena_pulse.so"
ENV
chmod 0644 "${OUT_DIR}/env_align.sh"
