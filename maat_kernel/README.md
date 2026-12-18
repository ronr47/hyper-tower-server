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
| `pmm.c/.h` | 4 KiB frame allocator from the Multiboot 1/2 memory map; usable/free bitmaps, refuses reserved and double frees |
| `ahci.c/.h` | polled AHCI driver: port discovery, IDENTIFY, LBA48 DMA read/write over scattered 4 KiB frames, error recovery |
| `nvme.c/.h` | polled NVMe driver: reset/enable, admin queue, IDENTIFY, one I/O queue pair, PRP read/write/flush, controller shutdown |
| `blkdev.c/.h` | one block-device interface over AHCI and NVMe; request splitting by the device's per-command limit; GPT partitions as bounds-checked windows |
| `elf_load.c/.h` | static ELF64 loader from a partition into fresh PMM frames mapped through `vmm_wx`, with unload |
| `apic.c/.h` | 8259 PICs remapped and masked; local APIC bring-up (xAPIC or x2APIC); LAPIC timer calibrated against PIT channel 0, periodic and one-shot |
| `tests/elf_payload.c/.ld` | test program written into GPT partition 2 and run by the kernel |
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

## Physical memory (`pmm`)

* `pmm_parse_multiboot` reads the MB1 (flags bit 6) or MB2 (tag 6) memory map
  and records as reserved the info block and everything it points to: module
  table, modules, command lines, module strings, boot loader name, ELF
  section headers, drive, APM and VBE data. It fails rather than drop an
  entry (`STATUS_ERR_OVERFLOW`) or guess when there is no map.
* A frame is usable only inside an available region and outside every
  non-available region (reserved wins overlaps), every reserved span, the
  first 1 MiB and the bitmaps. Available regions are aligned inward,
  reserved ones outward. Frame 0 is never usable, so 0 means "no frame".
* Two bitmaps: `usable` is fixed at init, `free` changes. The bitmaps are
  placed in the first gap of available RAM that avoids every reserved span
  and region, not blindly after the kernel (QEMU puts the boot module there).
* `pmm_free` returns `STATUS_ERR_PERM` for a reserved frame,
  `STATUS_ERR_CORRUPT` for a double free and `STATUS_ERR_ARG` for an
  unaligned or untracked address; `pmm_vmm_alloc`/`pmm_vmm_free` plug it into
  `VmmSpace` and count rejected frees in `bad_frees`.
* `pmm_alloc_contig`/`pmm_free_contig` hand out and return runs of
  physically contiguous frames (lowest fit, nothing taken on failure; the
  whole range is checked before a free changes anything).
* In-kernel checks: map a PMM frame through `vmm_wx` with PMM-backed page
  tables, then allocate every usable frame, fill each with its own pattern,
  re-verify every pattern, re-run the ACPI checksums, the Multiboot parse and
  the GPT module parse, and free everything back.

## SATA (`ahci`)

* Registers go through accessors (UC MMIO in the kernel, a fake HBA in
  `tests/ahci_test.c`). The first implemented port with DET=3, IPM=1 and an
  ATA signature is used; engines are stopped before CLB/FB are programmed.
* One PRDT entry per 4 KiB frame, so buffers never need contiguous memory;
  up to 16 frames (64 KiB) per command. Frames above 4 GiB are refused unless
  CAP.S64A is set.
* IDENTIFY gives the disk size; a transfer past the end is refused before it
  reaches the device. A task-file or HBA error, a hang, or a short PRDBC is
  reported, and the port is restarted so the next command can run.
* q35 boot: the ABAR is mapped UC+NX through `vmm_wx`, bus mastering is
  enabled, the whole SATA disk is read into PMM frames (mapped contiguously),
  compared byte for byte with the GPT boot module and parsed as GPT; a
  pattern is written into partition 2, read back, and the sectors restored.

## NVMe (`nvme`)

* Registers through accessors (UC MMIO in the kernel, a fake controller in
  `tests/nvme_test.c` that fetches SQEs from memory and posts CQEs with phase
  tags). Init disables the controller first, programs AQA/ASQ/ACQ, enables
  with 4 KiB pages, then IDENTIFY controller (model, MDTS, namespace count)
  and namespace 1 (size, LBA format; metadata formats are refused), and
  creates I/O queue pair 1.
* Data buffers are frame lists: PRP1, PRP2 direct or a PRP list page; up to
  64 frames per command, further capped by MDTS.
* Every completion is matched by phase, command id and SQ id. An error status
  is reported and the queue stays usable; a foreign completion or a command
  that never completes marks the controller failed until re-initialised.
* Kernel checks in all three boots: BAR0 mapped UC+NX through `vmm_wx` (OVMF
  puts it at 768 GiB, outside the direct map), the whole namespace read into a
  `pmm_alloc_contig` buffer, compared with the GPT boot module and parsed,
  scattered PRP2/PRP-list reads, write/read-back/restore in partition 2,
  flush, queue deletion and a normal controller shutdown (CC.SHN).
  `run_qemu_test.sh` fails if `nvme.img` or `sata.img` differs from
  `gpt.img` afterwards.

## Block layer (`blkdev`)

* `BlkDev` wraps a driver's read/write call with its block size, block count
  and frames per command (AHCI: 16; NVMe: MDTS, at most 64). `blk_rw` checks
  the request once (frame count must match exactly, range inside the device)
  and splits it into commands; `blk_rw_contig` does the same for a
  contiguous buffer in batches that are whole commands.
* `blk_part_open` / `blk_part_find_type` turn a parsed GPT entry into a
  window: the GPT must describe this device (same LBA count) and the entry
  must lie in the usable range. Partition I/O uses relative LBAs and is
  refused before reaching the device if it leaves the partition.

## ELF loading (`elf_load`)

* Loads a static `ET_EXEC` x86_64 image from block 0 of a partition. Every
  `PT_LOAD` is checked before any frame is taken: inside the caller's VA
  window, no overflow, `filesz <= memsz`, file bytes inside the partition and
  the size cap, never W+X, no overlapping segments, entry in an executable
  segment; `PT_DYNAMIC`, `PT_INTERP` and `PT_TLS` are refused.
* A page shared by two segments must have the same permissions in both, so
  no page is mapped with the wrong rights. Frames are zeroed and filled
  through the direct map and mapped only when every page is complete; any
  failure unmaps and frees everything. The returned `ElfImage` records each
  page, and `elf_unload` frees only frames still mapped where it put them.
* Boot checks: `tests/elf_payload.c` (RX text, R rodata, RW data + two pages
  of bss) is written into partition 2 by `tests/make_gpt_image.sh`, loaded
  through `blkdev` from NVMe in every boot and from AHCI in q35, and run in
  ring 0. The CPU confirms writes to its text and rodata fault and executing
  its data faults; the return value proves its bss started zeroed; unloading
  returns every frame.

## Interrupts and timer (`apic`)

* `pic_disable` remaps both 8259s to vectors 0x20–0x2F and masks every line;
  their vectors get a handler that only counts, for spurious IRQ7/IRQ15.
* `lapic_init` checks the version register for an integrated APIC, masks every
  LVT entry the APIC implements, sets TPR 0 and enables it with spurious
  vector 0xFF. The kernel uses the mode firmware left: x2APIC through MSRs
  0x800+, otherwise the xAPIC page mapped UC+NX at `0xFFFFC00000100000`
  through `vmm_wx`.
* `lapic_calibrate` counts the LAPIC timer (divide 16) against PIT channel 0
  in mode 2, read with latch commands. Both clocks are sampled over the same
  window and the rate comes from the measured PIT ticks, so slow polling does
  not bias it. Every wait is bounded by `spin_limit` polls.
* `lapic_timer_periodic(hz)` / `lapic_timer_oneshot(us)` / `lapic_timer_stop`;
  handlers call `lapic_eoi` (the spurious vector does not).
* Host tests (`tests/apic_test.c`): a simulated PIC, PIT and LAPIC on one
  simulated clock check remap and masking, PIT waits across counter wrap,
  init refusals, calibration accuracy at several bus rates and poll speeds,
  and the periodic/one-shot register contract.
* Boot checks: calibrated twice (must agree within 2%); with IF=1 and the
  timer masked nothing arrives; 1 kHz periodic gives 100 ± 20 ticks in 100
  PIT ms; `hlt` is woken 5 of 5 times; a 5 ms one-shot fires exactly once; the
  1 kHz tick keeps running through the AHCI, NVMe and ELF checks, then stops.

## Known limits

* Not yet a higher-half kernel; `-mcmodel=kernel` would need PML4[511]/PDPT[510]
  and a split physical/virtual link.
* 2 MiB–4 GiB is mapped write-back, including MMIO holes; device drivers must
  remap MMIO as UC before use.
* AHCI and NVMe are polled with one command in flight and do not use
  interrupts; their timeouts still count polls, not wall time, although a
  calibrated timer now exists. AHCI handles 512-byte sectors
  only; NVMe uses namespace 1 and one I/O queue pair.
* PCI scan uses legacy port I/O only; the ECAM base is reported but not used.
* The PMM tracks frames below 4 GiB only (the extent of the direct map),
  and is single-CPU with no locking; contiguous runs are found by a linear
  scan.
* MB1 `config_table` has no defined size and is not reserved; ACPI-reclaim
  memory is never reclaimed.
* `cap_revoke` does not revoke capabilities derived from the revoked slot.
* `nvme_build_io_sqe` (storage_and_elf) and the NVMe driver both cap a
  command at one PRP list page; neither chains lists.
* Only the LAPIC timer interrupt is used: no IOAPIC routing, no MSI, one CPU.
  The ticks are counted, not yet used for scheduling or timeouts.
* `elf_load` handles static images only, up to 1 MiB mapped (256 pages) and
  16 `PT_LOAD` segments, with headers in the first 4 KiB. There is no user
  mode yet: the test program runs in ring 0 with supervisor pages.
  `storage_and_elf.c` still has the older in-memory `load_elf64_segments`.
