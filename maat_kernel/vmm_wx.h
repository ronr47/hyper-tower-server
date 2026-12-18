/* vmm_wx.h — 4 KiB page mapper for x86_64 4-level paging with W^X enforced.
 *
 * Rules:
 *  - A leaf may be writable or executable, never both; uncached (MMIO) leaves
 *    may not be executable.
 *  - Permissions live in the leaf only. Tables this module creates get
 *    permissive upper entries (P|RW, no NX; USER only if asked), so a leaf's
 *    X bit is never cancelled by an NX higher up.
 *  - Existing upper entries are never widened: if one forbids what the leaf
 *    asks for (NX, read-only, supervisor-only) the call fails with
 *    STATUS_ERR_PERM instead of changing permissions for its other pages.
 *  - An existing mapping is never replaced, and a huge page in the path is
 *    never split: both fail with STATUS_ERR_MAP.
 *  - Tables created by this module are marked with PTE bit 9 (available to
 *    software); only marked tables are freed, on map rollback or when unmap
 *    leaves them empty. Boot-time tables are never handed to the allocator.
 *
 * Page tables are reached through `hhdm + pa`, so the same code runs on the
 * kernel's direct map and on a host buffer in tests.
 */
#ifndef MAAT_VMM_WX_H
#define MAAT_VMM_WX_H

#include "storage_and_elf.h"

#define VMM_PROT_R     0u          /* readable (always implied by present) */
#define VMM_PROT_W     (1u << 0)
#define VMM_PROT_X     (1u << 1)
#define VMM_PROT_USER  (1u << 2)
#define VMM_PROT_UC    (1u << 3)   /* PCD|PWT: uncached, for MMIO */

#define VMM_PTE_P      (1ULL << 0)
#define VMM_PTE_RW     (1ULL << 1)
#define VMM_PTE_US     (1ULL << 2)
#define VMM_PTE_PWT    (1ULL << 3)
#define VMM_PTE_PCD    (1ULL << 4)
#define VMM_PTE_PS     (1ULL << 7)
#define VMM_PTE_OWNED  (1ULL << 9)  /* software bit: table allocated by vmm_wx */
#define VMM_PTE_NX     (1ULL << 63)
#define VMM_ADDR_MASK  0x000FFFFFFFFFF000ULL

typedef uint64_t (*VmmAllocFrame)(void *ctx);           /* 4 KiB-aligned PA, or 0 */
typedef void (*VmmFreeFrame)(void *ctx, uint64_t pa);
typedef void (*VmmFlush)(uint64_t va);                  /* invlpg; NULL on host */

typedef struct {
    uint64_t pml4_pa;
    uint64_t hhdm;            /* virtual address of physical 0 */
    VmmAllocFrame alloc;
    VmmFreeFrame free;
    VmmFlush flush;
    void *ctx;
} VmmSpace;

typedef struct {
    uint64_t pa;              /* physical address `va` translates to */
    uint64_t page_size;       /* 4 KiB, 2 MiB or 1 GiB */
    uint32_t prot;            /* effective VMM_PROT_* after all four levels */
} VmmInfo;

StatusCode vmm_map_4k(const VmmSpace *s, uint64_t va, uint64_t pa, uint32_t prot);

/* Removes the 4 KiB leaf at `va`, flushes it, and frees any vmm-owned table
 * left empty. *pa_out (optional) receives the old frame; the caller owns it. */
StatusCode vmm_unmap_4k(const VmmSpace *s, uint64_t va, uint64_t *pa_out);

/* Translate `va` (any page size). STATUS_ERR_MAP if not mapped. */
StatusCode vmm_query(const VmmSpace *s, uint64_t va, VmmInfo *out);

#endif /* MAAT_VMM_WX_H */
