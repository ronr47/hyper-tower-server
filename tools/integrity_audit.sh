#!/usr/bin/env bash
set -euo pipefail
echo "=== INTEGRITY AUDIT // $(hostname) ==="
systemctl show dailyaidecheck.service -p LoadState,ActiveState,UnitFileState 2>&1 || true
ls -la /etc/aide /var/log/aide 2>&1 || true
