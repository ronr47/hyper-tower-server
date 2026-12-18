/* pmm.h — physical frame allocator (4 KiB) fed by the Multiboot memory map.
 *
 * Two bitmaps: `usable` is fixed at init (ordinary RAM that may ever be handed
 * out), `free` tracks which usable frames are currently unallocated. A frame
 * is usable only if it lies inside an AVAILABLE region and outside every
 * non-available region (overlaps resolve to reserved), every reserved span
 * (kernel image, Multiboot info, boot modules, ...), the first 1 MiB, the
 * bitmaps themselves, and [max_pa, ...). Frame 0 is never usable, so 0 is the
 * "no frame" value.
 *
 * pmm_free accepts only a usable frame that is currently allocated: freeing
 * a reserved frame (ACPI, MMIO hole, kernel) or a free one is reported, never
 * silently turned into allocatable memory.
 *
 * Bitmaps are reached through `hhdm + pa`; the kernel passes max_pa = 4 GiB
 * because its direct map covers 0-4 GiB.
 */
#ifndef MAAT_PMM_H
#define MAAT_PMM_H

#include "discovery.h"

#define PMM_PAGE           4096ULL
#define PMM_LOW_RESERVED   0x100000ULL   /* BIOS, IVT, EBDA, VGA, option ROMs */
#define PMM_MAX_REGIONS    128u
#define PMM_MAX_RESERVED   80u

typedef enum {
    PMM_MEM_AVAILABLE = 1,     /* Multiboot type 1; every other type is reserved */
    PMM_MEM_RESERVED = 2,
    PMM_MEM_ACPI_RECLAIM = 3,
    PMM_MEM_ACPI_NVS = 4,
    PMM_MEM_BAD = 5
} PmmMemType;

typedef struct {
    uint64_t base, length;
    uint32_t type;
} PmmRegion;

typedef struct {
    uint64_t start, end;       /* [start, end) */
} PmmSpan;

typedef struct {
    uint64_t hhdm;
    const PmmRegion *regions;
    size_t nregions;
    const PmmSpan *reserved;
    size_t nreserved;
    uint64_t max_pa;           /* frames at or above this are not tracked */
} PmmConfig;

typedef struct {
    uint64_t *usable;
    uint64_t *free;
    uint64_t nframes, nwords;
    uint64_t usable_count, free_count;
    uint64_t bitmap_pa, bitmap_bytes;
    uint64_t hint;
    uint64_t bad_frees;        /* rejected frees routed through pmm_vmm_free */
} Pmm;

StatusCode pmm_init(Pmm *p, const PmmConfig *cfg);

/* One 4 KiB frame, or 0 when none is left. Contents are not cleared. */
uint64_t pmm_alloc(Pmm *p);

/* STATUS_ERR_ARG: unaligned or outside the tracked range.
 * STATUS_ERR_PERM: frame is reserved (never handed out).
 * STATUS_ERR_CORRUPT: frame is already free (double free). */
StatusCode pmm_free(Pmm *p, uint64_t pa);

bool pmm_is_usable(const Pmm *p, uint64_t pa);

/* Lowest run of count physically contiguous free frames (for DMA rings and
 * PRP lists), or 0 if no run that long exists, even when enough scattered
 * frames are free. Nothing is taken on failure. */
uint64_t pmm_alloc_contig(Pmm *p, uint64_t count);

/* Frees [pa, pa + count frames). The whole range is checked first and nothing
 * changes on error: STATUS_ERR_ARG (unaligned, zero, past the tracked range),
 * STATUS_ERR_PERM (a reserved frame inside), STATUS_ERR_CORRUPT (a frame
 * already free). */
StatusCode pmm_free_contig(Pmm *p, uint64_t pa, uint64_t count);

/* VmmSpace adapters: ctx is the Pmm. Rejected frees are counted in bad_frees. */
uint64_t pmm_vmm_alloc(void *ctx);
void pmm_vmm_free(void *ctx, uint64_t pa);

/* ---------------- Multiboot memory map ---------------- */
typedef struct {
    PmmRegion regions[PMM_MAX_REGIONS];
    size_t nregions;
    PmmSpan reserved[PMM_MAX_RESERVED];   /* info block and everything it points to */
    size_t nreserved;
} PmmBootMap;

/* Multiboot 1 (flags bit 6 mmap, bit 3 modules) or 2 (tag 6 mmap, tag 3
 * modules). Fails with STATUS_ERR_CORRUPT if there is no memory map and
 * STATUS_ERR_OVERFLOW if it has more entries than fit: an entry is never
 * dropped, because a dropped reserved entry would become allocatable. */
StatusCode pmm_parse_multiboot(const DiscPhysView *v, uint64_t magic, uint64_t info,
                               PmmBootMap *out);

#endif /* MAAT_PMM_H */
