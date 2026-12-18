#!/usr/bin/env bash
# Hosted unit tests for storage_and_elf.c and ipc_cap.c under ASan + UBSan.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build
gcc -std=c11 -O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined -fno-sanitize-recover=all \
    -Wall -Wextra -Wshadow -Werror \
    tests/host_test.c storage_and_elf.c ipc_cap.c -o build/host_test
./build/host_test
