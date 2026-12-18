# maat_kernel — freestanding x86_64 stage-1 kernel

Boots from Multiboot v1 or v2 into 64-bit long mode, then runs in-kernel
self-checks and reports over COM1.

```sh
./build_and_audit.sh        # build + audit (zero warnings, W^X segments, multiboot headers)
./tests/run_host_tests.sh   # hosted unit tests, ASan + UBSan
./run_qemu_test.sh          # boot under QEMU/TCG: mb1 (-kernel) and mb2 (GRUB; EFI+OVMF fallback)
```

A QEMU run passes only on exit status 33 (`isa-debug-exit` code 0x10) with
`MAAT: ALL CHECKS PASSED` on serial.

## Layout

| File | Role |
| --- | --- |
| `boot.asm` | 32-bit Multiboot entry → long mode; page tables, GDT/TSS, SSE/MXCSR |
| `linker.ld` | load at 1 MiB; one 4 KiB-aligned PT_LOAD per permission set |
| `kernel_main.c` | IDT, #PF/#DF handlers, self-checks (built `-mgeneral-regs-only`) |
| `storage_and_elf.c/.h` | arena, xoshiro256**, Q16.16 dot, NVMe SQE builder, GPT check, ELF64 loader |
| `ipc_cap.c/.h` | capability table with monotonic attenuation, SPSC IPC ring bound to an endpoint |
| `hw_spec.h` | packed hardware structs with static layout asserts, barriers, port I/O |
| `libk.c` | `memset`/`memcpy`/`memmove`/`memcmp` (GCC may emit calls even when freestanding) |

## Memory model

* Kernel linked and loaded at 1 MiB (physical = virtual), code model `small`.
* Identity map 0–4 GiB. 0–2 MiB uses 4 KiB pages: `.text` R-X, `.rodata` R--,
  everything else RW- with NX, page 0 not present. 2 MiB–4 GiB: 2 MiB pages, RW-, NX.
* Direct map (HHDM) of the same 4 GiB at `0xFFFF800000000000`, sharing the
  page directories, so no alias is ever writable and executable.
* `CR0.WP=1`, `EFER.NXE=1`. `#DF` runs on its own IST1 stack.

## Known limits

* Not yet a higher-half kernel; `-mcmodel=kernel` would need PML4[511]/PDPT[510]
  and a split physical/virtual link.
* 2 MiB–4 GiB is mapped write-back, including MMIO holes; device drivers must
  remap MMIO as UC before use.
* `cap_revoke` does not revoke capabilities derived from the revoked slot.
* The NVMe builder needs a 4 KiB-aligned PRP1 and does not chain PRP lists
  (max 513 pages per command).
