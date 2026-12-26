#!/usr/bin/env bash
# Build and run the three native hardware instruments: MEMLANE, NVFLOW, IPCPROOF.
# Each must compile warning-free and exit 0; the script stops at the first
# failure and exits with that instrument's status.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

CFLAGS=(-std=c11 -O3 -march=native -Wall -Wextra -Werror)
cc "${CFLAGS[@]}" -pthread memlane.c  -o memlane
cc "${CFLAGS[@]}"          nvflow.c   -o nvflow -lm
cc "${CFLAGS[@]}"          ipcproof.c -o ipcproof
echo "BUILD memlane nvflow ipcproof OK"

./memlane "${MEMLANE_LANES:-$(nproc)}" "${MEMLANE_MIB:-64}" "${MEMLANE_ROUNDS:-20}"
./nvflow "${NVFLOW_INTERVAL:-1}"
./ipcproof "${IPCPROOF_FRAMES:-100000}" "${IPCPROOF_WORDS:-64}"
echo "SOVEREIGN-FORGE all instruments passed"
