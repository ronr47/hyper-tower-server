#!/usr/bin/env bash
set -euo pipefail

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/sovereign_forge_${STAMP}}"
mkdir -p "$OUT"

echo "[*] Host & Kernel"
{
  uname -a
  cat /proc/cmdline
  uptime
} > "$OUT/host.txt"

echo "[*] Memory & ZRAM"
{
  free -h
  grep -E 'MemTotal|MemAvailable|AnonPages|Buffers|Cached|SwapTotal|SwapFree|Shmem' /proc/meminfo
} > "$OUT/mem.txt"

echo "[*] Accelerators & PCI"
{
  lspci -nnk | grep -EA3 'VGA|3D|Display|Accel|Processing accelerators' || true
  ls -la /dev/dri /dev/accel 2>/dev/null || true
} > "$OUT/accel.txt"

echo "[*] Local Inference & OpenCode Probes (Read-Only)"
{
  ss -tlnp | grep -E '18080|8080|11434|11435' || true
  curl -sf --max-time 2 http://127.0.0.1:18080/health || echo "llama-server /health: UNREACHABLE"
  curl -sf --max-time 2 http://127.0.0.1:18080/v1/models || echo "llama-server /v1/models: UNREACHABLE"
  curl -sf --max-time 2 http://127.0.0.1:18080/slots || echo "llama-server /slots: UNREACHABLE"
  command -v opencode && opencode --version || echo "opencode: NOT_FOUND"
} > "$OUT/inference_baseline.txt"

echo "[*] Block & SMART Summary"
{
  lsblk -o NAME,MOUNTPOINT,FSTYPE,SIZE,TRAN,MODEL
  df -hT / /boot /boot/efi
} > "$OUT/storage.txt"

echo "[*] Repo & Seal State"
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  {
    git rev-parse --abbrev-ref HEAD
    git status -s
    test -x ./bin/sovereign_shield && ./bin/sovereign_shield --verify || echo "sovereign_shield: MISSING"
  } > "$OUT/repo_seal.txt"
fi

echo "[+] Baseline written to $OUT"
