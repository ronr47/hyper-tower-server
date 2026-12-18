#!/usr/bin/env bash
set -euo pipefail

JSON_MODE=0
[[ "${1:-}" == "--json" ]] && JSON_MODE=1

# Helper: emit status
st_hw="PASS"
st_cpu="UNKNOWN"
st_mem="UNKNOWN"
st_sto="UNKNOWN"
st_net="UNKNOWN"
st_virt="UNKNOWN"
st_fw="UNKNOWN"
st_int="WARN"
st_svc="UNKNOWN"
st_bkp="UNKNOWN"

# 1. CPU & EPP
if [[ -r /sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference ]]; then
    epp="$(cat /sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference)"
    ppd="$(command -v powerprofilesctl >/dev/null && powerprofilesctl get || echo 'unknown')"
    if [[ "$epp" == "performance" && "$ppd" == "balanced" ]]; then
        st_cpu="WARN"
    else
        st_cpu="PASS"
    fi
fi

# 2. Memory
mem_avail_kb="$(awk '/MemAvailable:/ {print $2}' /proc/meminfo 2>/dev/null || echo 0)"
if [[ "$mem_avail_kb" -gt 6291456 ]]; then
    st_mem="PASS"
elif [[ "$mem_avail_kb" -gt 2097152 ]]; then
    st_mem="WARN"
else
    st_mem="FAIL"
fi

# 3. Storage (root usage)
root_use="$(df --output=pcent / | tail -1 | tr -dc '0-9')"
if [[ "${root_use:-100}" -lt 80 ]]; then
    st_sto="PASS"
elif [[ "${root_use:-100}" -lt 90 ]]; then
    st_sto="WARN"
else
    st_sto="FAIL"
fi

# 4. Network (BBR + FQ)
cc="$(sysctl -n net.ipv4.tcp_congestion_control 2>/dev/null || echo '')"
qd="$(sysctl -n net.core.default_qdisc 2>/dev/null || echo '')"
if [[ "$cc" == "bbr" && "$qd" == "fq" ]]; then
    st_net="PASS"
else
    st_net="WARN"
fi

# 5. Virtualization
if command -v virsh >/dev/null; then
    running_vms="$(virsh --connect qemu:///system list --state-running --name 2>/dev/null | grep -c . || true)"
    [[ "$running_vms" -ge 2 ]] && st_virt="PASS" || st_virt="WARN"
fi

# 6. Firewall (UFW)
if sudo -n ufw status 2>/dev/null | grep -q "Status: active"; then
    st_fw="PASS"
else
    st_fw="UNKNOWN"
fi

# 7. Integrity (AIDE)
# Judge by the last dailyaidecheck report (/var/log/aide/aide.log, mode 0640
# _aide:adm), not by whether aide.db exists: a present database says nothing
# about whether the check ran or what it found.
#   PASS  last run returned exit 0 (no changes) and is under 48h old
#   WARN  last run reported added/removed/changed entries (exit 1-7),
#         or the report is older than 48h
#   FAIL  last run was aborted (no DB, fatal error, signal, lock, bad config,
#         exit >= 14), or the systemd unit is currently in failed state
#   UNKNOWN  report missing or unreadable (user not in group adm)
AIDE_LOG="${AIDE_LOG:-/var/log/aide/aide.log}"
AIDE_MAX_AGE_S=172800
int_detail=""
if [[ -r "$AIDE_LOG" ]]; then
    aide_report="$(cat "$AIDE_LOG")"
    aide_age_s=$(( $(date +%s) - $(stat -L -c %Y "$AIDE_LOG") ))
    aide_rc="$(grep -oE 'AIDE returned with (a zero exit code|exit code [0-9]+)' <<<"$aide_report" \
        | head -1 | grep -oE '[0-9]+$|zero' || true)"
    [[ "$aide_rc" == "zero" ]] && aide_rc=0
    if grep -qE 'database not present|terminated (with signal|by fatal error|because lock|:)|interrupted before AIDE|aborted prematurely' <<<"$aide_report"; then
        st_int="FAIL"
        int_detail="$(grep -oE 'database not present|terminated[^*]*|interrupted before AIDE|aborted prematurely' <<<"$aide_report" \
            | head -1 | sed -E 's/[[:space:]]+$//')"
    elif [[ -z "$aide_rc" ]]; then
        st_int="FAIL"
        int_detail="no AIDE exit code in report"
    elif [[ "$aide_rc" -eq 0 ]]; then
        st_int="PASS"
        int_detail="no changes"
    elif [[ "$aide_rc" -le 7 ]]; then
        st_int="WARN"
        int_detail="changes detected (exit ${aide_rc}); review ${AIDE_LOG}"
    else
        st_int="FAIL"
        int_detail="AIDE exit code ${aide_rc}"
    fi
    if [[ "$st_int" == "PASS" && "$aide_age_s" -gt "$AIDE_MAX_AGE_S" ]]; then
        st_int="WARN"
        int_detail="last report is $(( aide_age_s / 3600 ))h old"
    fi
else
    int_detail="AIDE purged / no FIM configured"
fi
if systemctl is-failed --quiet dailyaidecheck.service; then
    st_int="FAIL"
    int_detail="${int_detail:+${int_detail}; }dailyaidecheck.service failed"
fi

# 8. Failed systemd units
failed_cnt="$(systemctl list-units --state=failed --no-legend 2>/dev/null | wc -l)"
[[ "$failed_cnt" -eq 0 ]] && st_svc="PASS" || st_svc="WARN"

# 9. Backup archive
BACKUP="/home/ron/backups/maat_kernel_06674f0_full_repo.tar.gz"
if [[ -f "$BACKUP" ]]; then
    st_bkp="PASS"
else
    st_bkp="FAIL"
fi

if [[ "$JSON_MODE" -eq 1 ]]; then
    cat <<JSON
{
  "host": "Dellamarie",
  "hardware": "${st_hw}",
  "cpu": "${st_cpu}",
  "memory": "${st_mem}",
  "storage": "${st_sto}",
  "network": "${st_net}",
  "virtualization": "${st_virt}",
  "firewall": "${st_fw}",
  "integrity": "${st_int}",
  "services": "${st_svc}",
  "backup": "${st_bkp}"
}
JSON
else
    echo "DELLAMARIE // SCG SYSTEM HEALTH"
    printf "  %-16s %s\n" "Hardware:"       "$st_hw"
    printf "  %-16s %s\n" "CPU:"            "$st_cpu"
    printf "  %-16s %s\n" "Memory:"         "$st_mem"
    printf "  %-16s %s\n" "Storage:"        "$st_sto"
    printf "  %-16s %s\n" "Network:"        "$st_net"
    printf "  %-16s %s\n" "Virtualization:" "$st_virt"
    printf "  %-16s %s\n" "Firewall:"       "$st_fw"
    printf "  %-16s %s%s\n" "Integrity:"    "$st_int" "${int_detail:+ (${int_detail})}"
    printf "  %-16s %s\n" "Services:"       "$st_svc"
    printf "  %-16s %s\n" "Backup:"         "$st_bkp"
fi
