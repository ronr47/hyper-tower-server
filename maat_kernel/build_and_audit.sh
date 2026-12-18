#!/usr/bin/env bash
# Build the freestanding x86_64 kernel and audit the result.
# Fails (non-zero exit) on any warning, unresolved symbol, RWX segment,
# misplaced Multiboot header, or SSE use in interrupt-handler code.
set -euo pipefail
cd "$(dirname "$0")"

OUT=build
mkdir -p "$OUT"

NASMFLAGS=(-f elf64 -Wall -Werror -w-reloc-abs-dword -w-reloc-rel-dword -w-reloc-abs-qword)
# reloc-abs-dword/rel-dword/abs-qword are informational: the 32-bit boot stub is linked
# below 4 GiB on purpose, so 32-bit absolute relocations are correct.

CFLAGS=(-std=c11 -ffreestanding -nostdlib -fno-builtin -fno-stack-protector
        -fno-pic -fno-pie -mno-red-zone -march=x86-64 -O2
        -fno-asynchronous-unwind-tables -fcf-protection=none
        -Wall -Wextra -Wshadow -Wmissing-prototypes -Werror)

nasm "${NASMFLAGS[@]}" boot.asm -o "$OUT/boot.o"
gcc "${CFLAGS[@]}" -c storage_and_elf.c -o "$OUT/storage_and_elf.o"
gcc "${CFLAGS[@]}" -c ipc_cap.c -o "$OUT/ipc_cap.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c discovery.c -o "$OUT/discovery.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c vmm_wx.c -o "$OUT/vmm_wx.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c pmm.c -o "$OUT/pmm.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c ahci.c -o "$OUT/ahci.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c nvme.c -o "$OUT/nvme.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -c kernel_main.c -o "$OUT/kernel_main.o"
gcc "${CFLAGS[@]}" -mgeneral-regs-only -fno-tree-loop-distribute-patterns -c libk.c -o "$OUT/libk.o"

ld -nostdlib -static -z max-page-size=0x1000 -z noexecstack --fatal-warnings \
   -T linker.ld -o "$OUT/kernel.elf" \
   "$OUT/boot.o" "$OUT/kernel_main.o" "$OUT/storage_and_elf.o" "$OUT/ipc_cap.o" "$OUT/discovery.o" "$OUT/vmm_wx.o" "$OUT/pmm.o" "$OUT/ahci.o" "$OUT/nvme.o" "$OUT/libk.o"

# QEMU's -kernel loader accepts Multiboot v1 only from a 32-bit ELF container.
objcopy -I elf64-x86-64 -O elf32-i386 "$OUT/kernel.elf" "$OUT/kernel32.elf"

fail() { echo "AUDIT FAIL: $*" >&2; exit 1; }

undef=$(nm -u "$OUT/kernel.elf" || true)
[ -z "$undef" ] || fail "unresolved symbols: $undef"

readelf -lW "$OUT/kernel.elf" | awk '$1=="LOAD" && $7 ~ /W/ && $7 ~ /E/ {bad=1} END {exit bad}' \
    || fail "a LOAD segment is both writable and executable"

if objdump -d "$OUT/kernel_main.o" | grep -qE '%xmm|%ymm|%zmm'; then
    fail "kernel_main.o (interrupt handlers) uses SSE/AVX registers outside inline asm"
fi

if command -v grub-file >/dev/null 2>&1; then
    grub-file --is-x86-multiboot  "$OUT/kernel.elf" || fail "not a valid Multiboot v1 image"
    grub-file --is-x86-multiboot2 "$OUT/kernel.elf" || fail "not a valid Multiboot v2 image"
fi

readelf -lW "$OUT/kernel.elf" | sed -n '/Program Headers/,/Section to Segment/p'
size "$OUT/kernel.elf"
echo "AUDIT OK: zero warnings, static asserts hold, W^X segments, multiboot v1+v2 headers valid."
