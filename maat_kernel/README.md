# maat_kernel — freestanding x86_64 stage-1 kernel

Boots from Multiboot v1 or v2 into 64-bit long mode, then runs in-kernel
self-checks and reports over COM1.

```sh
./build_and_audit.sh        # build + audit (zero warnings, W^X segments, multiboot headers)
./tests/run_host_tests.sh   # hosted unit tests, ASan + UBSan
./run_qemu_test.sh          # boot under QEMU/TCG: mb1 (-kernel), q35 (mb1 on q35), mb2 (GRUB; EFI+OVMF fallback)
```

A QEMU run passes only on exit status 33 (`isa-debug-exit` code 0x10) with
`MAAT: ALL CHECKS PASSED` on serial, plus the discovery lines each case
requires (`DISC_NVMe`, `DISC_GPT`; q35 also `DISC_AHCI`, `DISC_ECAM`). Every
case attaches an NVMe drive and passes a 4 MiB `sgdisk` GPT image as the first
boot module (`-initrd` for mb1, `module2` for GRUB).

## Layout

| File | Role |
| --- | --- |
| `boot.asm` | 32-bit Multiboot entry → long mode; page tables, GDT/TSS, SSE/MXCSR |
| `linker.ld` | load at 1 MiB; one 4 KiB-aligned PT_LOAD per permission set |
| `kernel_main.c` | IDT, #PF/#DF handlers, self-checks (built `-mgeneral-regs-only`) |
| `storage_and_elf.c/.h` | arena, xoshiro256**, Q16.16 dot, NVMe SQE builder, GPT check, ELF64 loader |
| `ipc_cap.c/.h` | capability table with monotonic attenuation, SPSC IPC ring bound to an endpoint |
| `discovery.c/.h` | runtime discovery: RSDP (MB2 tag 14/15 or BIOS scan), RSDT/XSDT → MADT/HPET/MCFG, PCI scan with BAR sizing, GPT parse |
| `vmm_wx.c/.h` | 4 KiB map/unmap/query on the live page tables; W^X in the leaf, never widens shared entries, never replaces a mapping, frees only tables it created |
| `hw_spec.h` | packed hardware structs with static layout asserts, barriers, port I/O |
| `libk.c` | `memset`/`memcpy`/`memmove`/`memcmp` (GCC may emit calls even when freestanding) |

## Memory model

* Kernel linked and loaded at 1 MiB (physical = virtual), code model `small`.
* Identity map 0–4 GiB. 0–2 MiB uses 4 KiB pages: `.text` R-X, `.rodata` R--,
  everything else RW- with NX, page 0 not present. 2 MiB–4 GiB: 2 MiB pages, RW-, NX.
* Direct map (HHDM) of the same 4 GiB at `0xFFFF800000000000`, sharing the
  page directories, so no alias is ever writable and executable.
* `CR0.WP=1`, `EFER.NXE=1`. `#DF` runs on its own IST1 stack.

## Runtime discovery

* All physical reads go through a `DiscPhysView` window; firmware pointers
  outside it (e.g. an XSDT entry above 4 GiB) are counted as bad, never
  dereferenced. The kernel window is the direct map from 0x1000 to 4 GiB, so
  the BIOS data area at 0x40E (page 0) is refused rather than faulting and the
  scan falls through to 0xE0000–0xFFFFF.
* Every SDT is length-checked (≤ 1 MiB) and checksummed; a bad XSDT falls back
  to the RSDT. MADT entries with a zero or overrunning length stop the walk.
* PCI: brute-force scan of buses 0–255 via 0xCF8/0xCFC; AHCI (01:06:01, BAR5)
  and NVMe (01:08:02, BAR0) BARs are sized with memory decode disabled, then
  BAR and command register restored.
* GPT: primary header CRC (header_size up to 512), entry-array CRC, usable
  range, array placement, per-partition bounds, pairwise overlap, and the
  backup header mirroring the primary.
* In-kernel cross-checks: MADT LAPIC base == `IA32_APIC_BASE`; ≥ 1 CPU and
  IOAPIC; host bridge at 00:00.0; storage BARs power-of-two sized and aligned.

## Page mapping (`vmm_wx`)

* Permissions live in the leaf: tables it creates get P|RW upper entries with
  no NX, so an executable leaf is never cancelled by an NX higher up. W+X and
  executable-uncached requests fail with `STATUS_ERR_PERM`.
* An existing upper entry that forbids the request (NX, read-only,
  supervisor-only) is refused, not widened; a live leaf or a huge page in the
  path fails with `STATUS_ERR_MAP` (no silent replace, no split).
* Created tables carry PTE bit 9; unmap frees them once empty (parent cleared
  and flushed first), and boot tables are never freed. Map rolls back every
  table it created on failure.
* In-kernel checks map pages in PML4[384] and let the CPU confirm: write to a
  read-only page faults, code runs from a new RX page, the same bytes through
  an RW alias fault on execute, and unmap returns every table frame.

## Known limits

* Not yet a higher-half kernel; `-mcmodel=kernel` would need PML4[511]/PDPT[510]
  and a split physical/virtual link.
* 2 MiB–4 GiB is mapped write-back, including MMIO holes; device drivers must
  remap MMIO as UC before use.
* No AHCI/NVMe driver yet: discovery finds the controllers, but GPT is parsed
  from a boot module, not read from the drive.
* PCI scan uses legacy port I/O only; the ECAM base is reported but not used.
* `vmm_wx` takes frames from a caller-supplied allocator; there is no
  physical memory manager built from the Multiboot memory map yet.
* `cap_revoke` does not revoke capabilities derived from the revoked slot.
* The NVMe builder needs a 4 KiB-aligned PRP1 and does not chain PRP lists
  (max 513 pages per command).
