#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-/tmp/superpc_audit}"
./audit_align.sh "$OUT_DIR"
source "${OUT_DIR}/env_align.sh"

cc -std=c11 -O3 -march=native -Wall -Wextra -Werror -pthread \
    arena_pulse.c -o "${OUT_DIR}/arena_pulse"

cc -std=c11 -O3 -march=native -Wall -Wextra -Werror -fPIC -shared -DBUILD_SHARED_LIB \
    arena_pulse.c -o "${OUT_DIR}/libarena_pulse.so"

"${OUT_DIR}/arena_pulse" "$SUPERPC_CORES" 128 "${OUT_DIR}/arena_pulse.wal"
python3 ./verify_wal.py "${OUT_DIR}/arena_pulse.wal"
ls -lh "${OUT_DIR}/arena_pulse.wal" "${OUT_DIR}/libarena_pulse.so"
