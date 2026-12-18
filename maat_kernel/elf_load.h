/* elf_load.h — load a static x86_64 ELF executable from a partition into
 * fresh PMM frames mapped through vmm_wx.
 *
 * The image starts at block 0 of the partition. The ELF header and program
 * headers must lie in its first 4 KiB. Every PT_LOAD segment is checked
 * before anything is allocated:
 *   - inside [va_min, va_max), no overflow, filesz <= memsz, file bytes
 *     inside the partition and within max_file_bytes;
 *   - never writable and executable (STATUS_ERR_PERM);
 *   - no two segments overlap; the entry point lies in an executable one;
 *   - PT_DYNAMIC, PT_INTERP and PT_TLS are refused (static images only).
 * A page shared by two segments must have the same permissions in both
 * (STATUS_ERR_PERM otherwise), so no page is ever given the wrong ones.
 *
 * Frames are zeroed and filled through the direct map, and mapped only after
 * every page is complete. Any failure unmaps and frees everything the call
 * took. On success the ElfImage records every page, and elf_unload gives
 * them all back. */
#ifndef MAAT_ELF_LOAD_H
#define MAAT_ELF_LOAD_H

#include <stdbool.h>
#include <stdint.h>

#include "blkdev.h"
#include "pmm.h"
#include "vmm_wx.h"

#define ELF_MAX_PAGES  256u       /* 1 MiB of mapped image */
#define ELF_MAX_LOADS  16u        /* PT_LOAD segments */

typedef struct {
    uint64_t va;
    uint64_t pa;
    uint32_t prot;                /* VMM_PROT_W or VMM_PROT_X or 0 (read-only) */
} ElfPage;

typedef struct {
    uint64_t entry;
    uint64_t va_lo, va_hi;        /* page-aligned span of the mapped pages */
    uint32_t npages;
    ElfPage pages[ELF_MAX_PAGES];
} ElfImage;

typedef struct {
    const VmmSpace *vmm;
    Pmm *pmm;
    uint64_t hhdm;                /* virtual address of physical 0 */
    uint64_t va_min, va_max;      /* allowed window, page aligned */
    uint64_t max_file_bytes;      /* cap on bytes read from the partition */
} ElfLoadEnv;

/* STATUS_ERR_CORRUPT: not a static x86_64 ELF64 executable, or malformed
 * headers. STATUS_ERR_ARG: segment outside the window or partition, overlap,
 * bad entry, unsupported segment type. STATUS_ERR_PERM: W+X segment or a
 * shared page with conflicting permissions. STATUS_ERR_OVERFLOW: more than
 * ELF_MAX_PAGES pages or ELF_MAX_LOADS segments. STATUS_ERR_NOMEM, block
 * and vmm errors are passed through. */
StatusCode elf_load_part(const ElfLoadEnv *e, const BlkPart *part, ElfImage *img);

/* Unmap and free every page of img. Continues past errors and returns the
 * first; a page whose mapping does not match the record is not freed. */
StatusCode elf_unload(const ElfLoadEnv *e, ElfImage *img);

#endif /* MAAT_ELF_LOAD_H */
