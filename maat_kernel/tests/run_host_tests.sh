#!/usr/bin/env bash
# Hosted unit tests for storage_and_elf.c, ipc_cap.c, discovery.c, vmm_wx.c, pmm.c, ahci.c, nvme.c, blkdev.c, elf_load.c and apic.c under ASan + UBSan.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p build
SAN=(-std=c11 -O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined -fno-sanitize-recover=all
     -Wall -Wextra -Wshadow -Werror)
gcc "${SAN[@]}" tests/host_test.c storage_and_elf.c ipc_cap.c -o build/host_test
./build/host_test
tests/make_gpt_image.sh build/gpt_test.img
gcc "${SAN[@]}" tests/discovery_test.c discovery.c storage_and_elf.c -o build/discovery_test
./build/discovery_test build/gpt_test.img
gcc "${SAN[@]}" tests/vmm_test.c vmm_wx.c -o build/vmm_test
./build/vmm_test
gcc "${SAN[@]}" tests/pmm_test.c pmm.c vmm_wx.c discovery.c storage_and_elf.c -o build/pmm_test
./build/pmm_test
gcc "${SAN[@]}" tests/ahci_test.c ahci.c -o build/ahci_test
./build/ahci_test
gcc "${SAN[@]}" tests/nvme_test.c nvme.c -o build/nvme_test
./build/nvme_test
gcc "${SAN[@]}" tests/blk_elf_test.c blkdev.c elf_load.c pmm.c vmm_wx.c discovery.c storage_and_elf.c \
    ahci.c nvme.c -o build/blk_elf_test
./build/blk_elf_test
gcc "${SAN[@]}" tests/apic_test.c apic.c -o build/apic_test
./build/apic_test
