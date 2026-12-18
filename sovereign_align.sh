#!/usr/bin/env bash
set -euo pipefail

APPLY=0
[[ "${1:-}" == "--apply" ]] && APPLY=1

printf "\033[1;37m=== SOVEREIGN HARDWARE AUDIT & ALIGNMENT ===\033[0m\n"

CORES=$(nproc)
RAM_KB=$(awk '/MemTotal/ {print $2}' /proc/meminfo)
RAM_GB=$(( RAM_KB / 1024 / 1024 ))
# getconf prints "undefined" or nothing on some kernels; fall back to sysfs.
L3_CACHE=$(getconf LEVEL3_CACHE_SIZE 2>/dev/null || true)
if [[ ! "$L3_CACHE" =~ ^[1-9][0-9]*$ ]]; then
    L3_CACHE=$(cat /sys/devices/system/cpu/cpu0/cache/index3/size 2>/dev/null || echo unknown)
fi
# Highest SIMD level wins, whatever order the flags appear in.
SIMD=scalar
FLAGS=$(grep -m1 -E '^(flags|Features)' /proc/cpuinfo || true)
for isa in avx512f avx2 sve neon asimd; do
    if [[ " $FLAGS " == *" $isa "* ]]; then SIMD=$isa; break; fi
done
NUMA_NODES=$(compgen -G '/sys/devices/system/node/node[0-9]*' | wc -l)
(( NUMA_NODES > 0 )) || NUMA_NODES=1

printf "TOPOLOGY : %d Cores | %d GB RAM | L3: %s | SIMD: %s | NUMA: %d\n" \
    "$CORES" "$RAM_GB" "$L3_CACHE" "${SIMD^^}" "$NUMA_NODES"

check_param() {
    local label="$1" path="$2" target="$3"
    if [[ ! -e "$path" ]]; then
        printf "  [SKIP] %-28s (unavailable)\n" "$label"
        return
    fi
    local cur
    cur=$(cat "$path" 2>/dev/null | tr -d '\n' || echo "err")
    # "[x]" targets name the selected entry of a sysfs menu such as
    # "always [madvise] never"; every other target must match exactly.
    local ok=0
    if [[ "$target" == \[*\] ]]; then
        [[ " $cur " == *" $target "* ]] && ok=1
    else
        [[ "$cur" == "$target" ]] && ok=1
    fi
    if (( ok )); then
        printf "  [\033[32mOK\033[0m]   %-28s = %s\n" "$label" "$cur"
    else
        printf "  [\033[33mDRIFT\033[0m] %-28s = %s (target: %s)\n" "$label" "$cur" "$target"
        if [[ $APPLY -eq 1 && $EUID -eq 0 ]]; then
            local value="${target#[}"
            value="${value%]}"
            if echo "$value" 2>/dev/null > "$path"; then
                printf "         -> Aligned to %s\n" "$value"
            else
                printf "         -> FAILED to write %s\n" "$value"
            fi
        fi
    fi
}

printf "\n--- KERNEL & MEMORY DETERMINISM ---\n"
check_param "vm.swappiness" "/proc/sys/vm/swappiness" "1"
check_param "THP Defrag" "/sys/kernel/mm/transparent_hugepage/defrag" "[madvise]"
check_param "Perf Paranoia" "/proc/sys/kernel/perf_event_paranoid" "1"
check_param "Timer Migration" "/proc/sys/kernel/timer_migration" "0"

if [[ -f /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor ]]; then
    check_param "CPU0 Governor" "/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor" "performance"
    if [[ $APPLY -eq 1 && $EUID -eq 0 ]]; then
        for g in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
            echo performance > "$g" 2>/dev/null || true
        done
    fi
fi

printf "\n--- NVMe & BLOCK QUEUE SOVEREIGNTY ---\n"
for q in /sys/block/nvme*n*/queue/scheduler; do
    [[ -e "$q" ]] || continue
    dev=$(echo "$q" | cut -d'/' -f4)
    check_param "NVMe Scheduler ($dev)" "$q" "[none]"
done

printf "\n--- CHROME / DEVTOOLS MCP BLOAT & ORPHAN SCAN ---\n"
ORPHANS=$(pgrep -fa 'chrome-devtools-mcp|lighthouse|--enable-automation' || true)
if [[ -z "$ORPHANS" ]]; then
    printf "  [\033[32mCLEAN\033[0m] Zero orphaned DevTools MCP or headless Lighthouse daemons.\n"
else
    printf "  [\033[31mNOISE\033[0m] Active instrumentation daemons holding V8 contexts:\n%s\n" "$ORPHANS"
fi

mkdir -p /dev/shm/sovereign
printf "  [\033[32mARENA\033[0m] Shared-memory directory ready at /dev/shm/sovereign\n"
