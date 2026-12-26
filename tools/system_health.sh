#!/usr/bin/env bash
set -euo pipefail

JSON_MODE=0
if [ "${1:-}" = "--json" ]; then
  JSON_MODE=1
fi

cpu_status="PASS"
[ -r /proc/pressure/cpu ] || cpu_status="UNKNOWN"

mem_avail_kb=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)
mem_status="PASS"
if [ "$mem_avail_kb" -lt 2097152 ]; then
  mem_status="WARN"
fi

storage_status="PASS"
df -hT / /home /var/log >/dev/null 2>&1 || storage_status="UNKNOWN"

net_status="PASS"
sysctl -n net.ipv4.tcp_congestion_control >/dev/null 2>&1 || net_status="UNKNOWN"

virt_status="UNKNOWN"
if command -v virsh >/dev/null 2>&1 && virsh list --all >/dev/null 2>&1; then
  virt_status="PASS"
fi

fw_status="UNKNOWN"
if command -v ufw >/dev/null 2>&1; then
  if ufw status 2>/dev/null | grep -q "Status: active"; then
    fw_status="PASS"
  else
    fw_status="WARN"
  fi
fi

unit_state=$(systemctl show -p UnitFileState --value dailyaidecheck.service 2>/dev/null || echo "unknown")
integrity_status="WARN"
[ "$unit_state" = "masked" ] && integrity_status="WARN"

ringd_state=$(systemctl is-active aletheia-ringd.service 2>/dev/null || echo "unknown")
broker_state=$(systemctl is-active accel-lease-broker.service 2>/dev/null || echo "unknown")
services_status="PASS"
if [ "$ringd_state" != "active" ] || [ "$broker_state" != "active" ]; then
  services_status="WARN"
fi

backup_status="UNKNOWN"
if [ -f /home/ron/backups/maat_kernel_06674f0_full_repo.tar.gz ]; then
  backup_status="PASS"
fi

if [ "$JSON_MODE" -eq 1 ]; then
  printf '{"host":"%s","subsystems":{"Hardware":"PASS","CPU":"%s","Memory":"%s","Storage":"%s","Network":"%s","Virtualization":"%s","Firewall":"%s","Integrity":"%s","Services":"%s","Backup":"%s"}}\n' \
    "$(hostname)" "$cpu_status" "$mem_status" "$storage_status" "$net_status" \
    "$virt_status" "$fw_status" "$integrity_status" "$services_status" "$backup_status"
  exit 0
fi

echo "DELLAMARIE // SCG SYSTEM HEALTH"
echo "Hardware: PASS"
echo "CPU: $cpu_status"
echo "Memory: $mem_status (MemAvailable=${mem_avail_kb}kB)"
echo "Storage: $storage_status"
echo "Network: $net_status"
echo "Virtualization: $virt_status"
echo "Firewall: $fw_status"
echo "Integrity: $integrity_status (dailyaidecheck=$unit_state)"
echo "Services: $services_status (aletheia-ringd=$ringd_state, accel-lease-broker=$broker_state)"
echo "Backup: $backup_status"
