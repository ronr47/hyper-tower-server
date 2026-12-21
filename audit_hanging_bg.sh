#!/usr/bin/env bash
set -u

STAMP="$(date +%Y%m%d_%H%M%S)"
OUT="${1:-$HOME/Desktop/bg_hang_audit_${STAMP}}"
mkdir -p "$OUT"

{
  echo "=== TIMESTAMP ==="
  date -Is

  echo "=== DETACHED / BACKGROUND PROCESSES (PPID=1 OR NO TTY) ==="
  ps -eo pid:7,ppid:7,pgid:7,sid:7,stat:6,etimes:9,pcpu:6,pmem:6,tty:10,cmd --sort=-etimes \
    | awk 'NR==1 || $2==1 || $9=="?"' \
    | grep -vE '\[.*\]|systemd|dbus|udevd|polkit|NetworkManager|wpa_supplicant|accounts-daemon|rtkit|pipewire|wireplumber|gnome-|gvfs|xdg-|ibus|at-spi' \
    | head -n 80

  echo "=== HIGH-CPU OR LONG-RUNNING (>10m) USER PROCESSES ==="
  ps -eo pid:7,ppid:7,stat:6,etimes:9,pcpu:6,pmem:6,tty:10,cmd --sort=-pcpu \
    | awk 'NR==1 || ($5+0)>=15.0 || ($4+0)>=600' \
    | head -n 50

  echo "=== ZOMBIES / UNINTERRUPTIBLE D-STATE ==="
  ps -eo pid:7,ppid:7,stat:6,etimes:9,wchan:18,cmd \
    | awk 'NR==1 || $3 ~ /^[ZD]/'

  echo "=== SUBSTRATE / AI / WORKER WATCH ==="
  pgrep -af 'llama-server|opencode|sforge|cargo|rustc|node|python3|claude|caddy|docker' 2>&1 || true

  echo "=== LISTENING LOOPBACK & LOCAL PORTS ==="
  ss -tlpn 2>&1 || netstat -tlpn 2>&1 || true

  echo "=== FAILED / DEGRADED SYSTEMD UNITS ==="
  systemctl --failed --no-pager 2>&1 || true
  systemctl --user --failed --no-pager 2>&1 || true
} | tee "$OUT/bg_audit.txt"

echo "SAVED: $OUT/bg_audit.txt"
