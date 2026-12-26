#!/usr/bin/env bash
set -euo pipefail
umask 077
report="${1:-$(mktemp -d ./audit.XXXXXX)}"
mkdir -p -- "$report"
{
    printf 'MAAT host=%s kernel=%s utc=%s\n' \
        "$(hostname)" "$(uname -r)" "$(date -u +%FT%TZ)"
    grep -E '^(Cpus_allowed_list|Mems_allowed_list):' /proc/self/status
    grep -E '^(MemTotal|MemAvailable|SwapTotal|SwapFree):' /proc/meminfo
    printf '\n=== PRESSURE ===\n'
    for f in /proc/pressure/{cpu,memory,io}; do
        if [[ -r "$f" ]]; then
            printf '%s ' "${f##*/}"
            head -n1 "$f"
        else
            printf '%s UNAVAILABLE\n' "$f"
        fi
    done
    printf '\n=== CPU GOVERNORS ===\n'
    for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
        [[ ! -r "$f" ]] || cat "$f"
    done | sort | uniq -c
    printf '\n=== BLOCK DEVICES ===\n'
    if command -v lsblk >/dev/null; then
        lsblk -o NAME,TYPE,SIZE,ROTA,MOUNTPOINTS ||
            printf 'lsblk unavailable\n'
    else
        printf 'lsblk unavailable\n'
    fi
    printf '\n=== TOP RESIDENT PROCESSES ===\n'
    ps -eo pid,rss,comm --sort=-rss | sed -n '1,16p'
    printf '\n=== CGROUP LIMITS (root view) ===\n'
    for f in /sys/fs/cgroup/{cpu.max,memory.max,memory.current}; do
        [[ ! -r "$f" ]] ||
            printf '%s=%s\n' "${f##*/}" "$(cat "$f")"
    done
    if [[ -r /proc/sys/vm/swappiness ]]; then
        printf 'vm.swappiness=%s (observed, not tuned)\n' \
            "$(cat /proc/sys/vm/swappiness)"
    fi
    if command -v systemctl >/dev/null &&
       [[ -d /run/systemd/system ]]; then
        printf '\n=== RUNNING SERVICES (review only) ===\n'
        systemctl --no-pager --plain --no-legend list-units \
            --type=service --state=running ||
            printf 'service inventory unavailable\n'
    fi
} > "$report/snapshot.txt"
printf 'AUDIT %s/snapshot.txt | no persistent changes\n' "$report"
