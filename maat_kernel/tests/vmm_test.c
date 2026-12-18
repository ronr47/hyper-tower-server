/* vmm_test.c — hosted tests for vmm_wx.c under ASan + UBSan.
 * Page tables live in a host buffer; hhdm = buffer address, so "physical"
 * addresses are offsets into it. The allocator tracks every frame, so a free
 * of a frame it never handed out (e.g. a boot table) or a double free fails. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../vmm_wx.h"

static int g_fail;
static int g_pass;

#define CHECK(cond)                                                            \
    do {                                                                       \
        if (cond) {                                                            \
            g_pass++;                                                          \
        } else {                                                               \
            g_fail++;                                                          \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);    \
        }                                                                      \
    } while (0)

#define NFRAMES   64u
#define PML4_PA   0x1000u
#define POOL_FIRST 8u           /* frames 2..7 reserved for hand-built "boot" tables */

typedef struct {
    uint8_t *mem;
    bool used[NFRAMES];
    int live;
    int fail_after;            /* -1 = never; otherwise allocs allowed before failing */
    int bad_frees;
    int flushes;
} Pool;

static Pool g_pool;

static uint64_t pool_alloc(void *ctx) {
    Pool *p = ctx;
    if (p->fail_after == 0) return 0;
    if (p->fail_after > 0) p->fail_after--;
    for (unsigned i = POOL_FIRST; i < NFRAMES; i++) {
        if (!p->used[i]) {
            p->used[i] = true;
            p->live++;
            memset(p->mem + (size_t)i * 4096u, 0xA5, 4096u);   /* vmm must zero it */
            return (uint64_t)i * 4096u;
        }
    }
    return 0;
}

static void pool_free(void *ctx, uint64_t pa) {
    Pool *p = ctx;
    uint64_t i = pa / 4096u;
    if (pa % 4096u || i < POOL_FIRST || i >= NFRAMES || !p->used[i]) {
        p->bad_frees++;
        return;
    }
    p->used[i] = false;
    p->live--;
}

static void count_flush(uint64_t va) {
    (void)va;
    g_pool.flushes++;
}

static uint64_t *tbl(uint64_t pa) { return (uint64_t *)(void *)(g_pool.mem + pa); }

static VmmSpace fresh_space(void) {
    memset(g_pool.mem, 0, (size_t)NFRAMES * 4096u);
    memset(g_pool.used, 0, sizeof(g_pool.used));
    g_pool.live = 0;
    g_pool.fail_after = -1;
    g_pool.bad_frees = 0;
    g_pool.flushes = 0;
    VmmSpace s = { PML4_PA, (uint64_t)(uintptr_t)g_pool.mem, pool_alloc, pool_free, count_flush,
                   &g_pool };
    return s;
}

/* Upper entries on the walk to `va` must carry no NX (the leaf decides X). */
static bool walk_has_no_upper_nx(uint64_t va) {
    uint64_t pa = PML4_PA;
    for (int level = 3; level >= 1; level--) {
        uint64_t e = tbl(pa)[(va >> (12 + 9 * level)) & 0x1FF];
        if (!(e & VMM_PTE_P) || (e & VMM_PTE_NX)) return false;
        pa = e & VMM_ADDR_MASK;
    }
    return true;
}

static uint64_t leaf_of(uint64_t va) {
    uint64_t pa = PML4_PA;
    for (int level = 3; level >= 1; level--) {
        uint64_t e = tbl(pa)[(va >> (12 + 9 * level)) & 0x1FF];
        if (!(e & VMM_PTE_P)) return 0;
        pa = e & VMM_ADDR_MASK;
    }
    return tbl(pa)[(va >> 12) & 0x1FF];
}

int main(void) {
    g_pool.mem = aligned_alloc(4096, (size_t)NFRAMES * 4096u);
    if (!g_pool.mem) return 1;
    VmmSpace s;
    VmmInfo q;
    const uint64_t A = 0xFFFFC00000001000ULL;   /* PML4[384] */
    const uint64_t B = 0xFFFFC00000002000ULL;   /* same PT as A */

    /* ---- argument and policy rejection: nothing allocated ---- */
    s = fresh_space();
    CHECK(vmm_map_4k(&s, A, 0x200000, VMM_PROT_W | VMM_PROT_X) == STATUS_ERR_PERM);
    CHECK(vmm_map_4k(&s, A, 0x200000, VMM_PROT_X | VMM_PROT_UC) == STATUS_ERR_PERM);
    CHECK(vmm_map_4k(&s, A + 8, 0x200000, VMM_PROT_W) == STATUS_ERR_ARG);
    CHECK(vmm_map_4k(&s, A, 0x200008, VMM_PROT_W) == STATUS_ERR_ARG);
    CHECK(vmm_map_4k(&s, 0x0000900000000000ULL, 0x200000, VMM_PROT_W) == STATUS_ERR_ARG);
    CHECK(vmm_map_4k(&s, A, 1ULL << 52, VMM_PROT_W) == STATUS_ERR_ARG);
    CHECK(vmm_map_4k(&s, A, 0x200000, 1u << 7) == STATUS_ERR_ARG);
    CHECK(vmm_map_4k(NULL, A, 0x200000, VMM_PROT_W) == STATUS_ERR_ARG);
    CHECK(g_pool.live == 0 && g_pool.bad_frees == 0);

    /* ---- RW data page: 3 tables created, leaf NX + RW ---- */
    CHECK(vmm_map_4k(&s, A, 0x200000, VMM_PROT_W) == STATUS_OK);
    CHECK(g_pool.live == 3);
    uint64_t la = leaf_of(A);
    CHECK((la & VMM_PTE_RW) && (la & VMM_PTE_NX) && (la & VMM_ADDR_MASK) == 0x200000);
    CHECK(vmm_query(&s, A + 0x123, &q) == STATUS_OK && q.pa == 0x200123 && q.page_size == 4096 &&
          q.prot == VMM_PROT_W);
    CHECK((tbl(PML4_PA)[384] & VMM_PTE_OWNED) != 0);

    /* ---- RX code page in the same tables: no NX anywhere above the leaf ---- */
    int fl = g_pool.flushes;
    CHECK(vmm_map_4k(&s, B, 0x201000, VMM_PROT_X) == STATUS_OK);
    CHECK(g_pool.live == 3 && g_pool.flushes == fl + 1);
    CHECK(walk_has_no_upper_nx(B));
    uint64_t lb = leaf_of(B);
    CHECK(!(lb & VMM_PTE_RW) && !(lb & VMM_PTE_NX));
    CHECK(vmm_query(&s, B, &q) == STATUS_OK && q.prot == VMM_PROT_X);

    /* ---- never replace a live mapping ---- */
    CHECK(vmm_map_4k(&s, A, 0x300000, VMM_PROT_R) == STATUS_ERR_MAP);
    CHECK((leaf_of(A) & VMM_ADDR_MASK) == 0x200000 && g_pool.live == 3);

    /* ---- uncached MMIO page: PCD|PWT, NX ---- */
    CHECK(vmm_map_4k(&s, A + 0x2000, 0xFEBF0000, VMM_PROT_W | VMM_PROT_UC) == STATUS_OK);
    uint64_t lm = leaf_of(A + 0x2000);
    CHECK((lm & VMM_PTE_PCD) && (lm & VMM_PTE_PWT) && (lm & VMM_PTE_NX));
    CHECK(vmm_query(&s, A + 0x2000, &q) == STATUS_OK && q.prot == (VMM_PROT_W | VMM_PROT_UC));

    /* ---- user page under supervisor-only owned upper entries: refused, not widened ---- */
    CHECK(vmm_map_4k(&s, A + 0x3000, 0x202000, VMM_PROT_USER) == STATUS_ERR_PERM);
    CHECK(!(tbl(PML4_PA)[384] & VMM_PTE_US));
    /* user page in a fresh PML4 slot: every level US */
    const uint64_t U = 0x0000400000000000ULL;   /* PML4[128] */
    CHECK(vmm_map_4k(&s, U, 0x203000, VMM_PROT_USER | VMM_PROT_W) == STATUS_OK);
    CHECK(vmm_query(&s, U, &q) == STATUS_OK && q.prot == (VMM_PROT_USER | VMM_PROT_W));
    CHECK(g_pool.live == 6);

    /* ---- unmap: tables survive while shared, all freed at the end ---- */
    uint64_t old = 0;
    CHECK(vmm_unmap_4k(&s, B, &old) == STATUS_OK && old == 0x201000 && g_pool.live == 6);
    CHECK(vmm_query(&s, B, &q) == STATUS_ERR_MAP);
    CHECK(vmm_unmap_4k(&s, B, NULL) == STATUS_ERR_MAP);
    CHECK(vmm_unmap_4k(&s, A + 0x2000, NULL) == STATUS_OK && g_pool.live == 6);
    CHECK(vmm_unmap_4k(&s, A, NULL) == STATUS_OK && g_pool.live == 3);
    CHECK(tbl(PML4_PA)[384] == 0);
    CHECK(vmm_unmap_4k(&s, U, NULL) == STATUS_OK && g_pool.live == 0 && tbl(PML4_PA)[128] == 0);
    CHECK(g_pool.bad_frees == 0);

    /* ---- out of memory at each depth: full rollback ---- */
    for (int ok_allocs = 0; ok_allocs < 3; ok_allocs++) {
        s = fresh_space();
        g_pool.fail_after = ok_allocs;
        CHECK(vmm_map_4k(&s, A, 0x200000, VMM_PROT_W) == STATUS_ERR_NOMEM);
        CHECK(g_pool.live == 0 && g_pool.bad_frees == 0 && tbl(PML4_PA)[384] == 0);
    }
    /* OOM after an existing PML4 entry: only the new tables roll back */
    s = fresh_space();
    CHECK(vmm_map_4k(&s, A, 0x200000, VMM_PROT_W) == STATUS_OK);
    g_pool.fail_after = 1;
    const uint64_t far = 0xFFFFC00040000000ULL;   /* same PML4 entry, new PDPT slot */
    CHECK(vmm_map_4k(&s, far, 0x200000, VMM_PROT_W) == STATUS_ERR_NOMEM);
    CHECK(g_pool.live == 3 && g_pool.bad_frees == 0 && vmm_query(&s, A, &q) == STATUS_OK);

    /* ---- boot-style tables (not owned): rules and no frees ---- */
    s = fresh_space();
    /* PML4[0] -> PDPT @0x2000 -> PD @0x3000; PD[0] -> PT @0x4000 (4 KiB), PD[1] = 2 MiB page */
    tbl(PML4_PA)[0] = 0x2000 | VMM_PTE_P | VMM_PTE_RW;
    tbl(0x2000)[0] = 0x3000 | VMM_PTE_P | VMM_PTE_RW;
    tbl(0x3000)[0] = 0x4000 | VMM_PTE_P | VMM_PTE_RW;
    tbl(0x3000)[1] = 0x200000 | VMM_PTE_P | VMM_PTE_RW | VMM_PTE_PS | VMM_PTE_NX;
    tbl(0x4000)[5] = 0x5000 | VMM_PTE_P | VMM_PTE_RW | VMM_PTE_NX;
    /* 1 GiB page at PDPT[3] */
    tbl(0x2000)[3] = 0xC0000000ULL | VMM_PTE_P | VMM_PTE_PS;
    CHECK(vmm_map_4k(&s, 0x200000 + 0x1000, 0x9000, VMM_PROT_R) == STATUS_ERR_MAP);  /* in 2 MiB */
    CHECK(vmm_map_4k(&s, 0xC0001000ULL, 0x9000, VMM_PROT_R) == STATUS_ERR_MAP);      /* in 1 GiB */
    CHECK(vmm_unmap_4k(&s, 0x200000, NULL) == STATUS_ERR_MAP);                       /* not 4 KiB */
    CHECK(vmm_query(&s, 0x212345, &q) == STATUS_OK && q.pa == 0x212345 && q.page_size == (2u << 20) &&
          q.prot == VMM_PROT_W);
    CHECK(vmm_query(&s, 0xC0ABCDEFULL, &q) == STATUS_OK && q.pa == 0xC0ABCDEFULL &&
          q.page_size == (1u << 30) && q.prot == VMM_PROT_X);
    CHECK(vmm_map_4k(&s, 0x6000, 0x6000, VMM_PROT_X) == STATUS_OK && g_pool.live == 0);
    CHECK(vmm_map_4k(&s, 0x5000, 0x7000, VMM_PROT_W) == STATUS_ERR_MAP);            /* live leaf */
    /* NX or read-only on a shared upper entry: refused, entry untouched */
    tbl(0x2000)[0] |= VMM_PTE_NX;
    CHECK(vmm_map_4k(&s, 0x7000, 0x7000, VMM_PROT_X) == STATUS_ERR_PERM);
    CHECK(vmm_map_4k(&s, 0x7000, 0x7000, VMM_PROT_W) == STATUS_OK);   /* NX leaf is fine */
    CHECK(vmm_query(&s, 0x6000, &q) == STATUS_OK && q.prot == VMM_PROT_R);   /* NX above wins */
    tbl(0x2000)[0] &= ~VMM_PTE_RW;
    CHECK(vmm_map_4k(&s, 0x8000, 0x8000, VMM_PROT_W) == STATUS_ERR_PERM);
    CHECK((tbl(0x2000)[0] & VMM_PTE_NX) && !(tbl(0x2000)[0] & VMM_PTE_RW));
    /* unmapping every 4 KiB leaf in boot tables never frees them */
    CHECK(vmm_unmap_4k(&s, 0x5000, NULL) == STATUS_OK);
    CHECK(vmm_unmap_4k(&s, 0x6000, NULL) == STATUS_OK);
    CHECK(vmm_unmap_4k(&s, 0x7000, NULL) == STATUS_OK);
    CHECK(g_pool.bad_frees == 0 && (tbl(0x3000)[0] & VMM_PTE_P) && (tbl(PML4_PA)[0] & VMM_PTE_P));
    /* PS in a PML4 entry is reserved */
    tbl(PML4_PA)[1] = 0x8000000000ULL | VMM_PTE_P | VMM_PTE_PS;
    CHECK(vmm_query(&s, 0x8000000000ULL, &q) == STATUS_ERR_CORRUPT);
    CHECK(vmm_query(&s, 0x0000700000000000ULL, &q) == STATUS_ERR_MAP);
    CHECK(vmm_query(&s, 0x0000900000000000ULL, &q) == STATUS_ERR_ARG);

    /* ---- 600 pages across a PT boundary, then all unmapped ---- */
    s = fresh_space();
    const uint64_t base = 0xFFFFC00000000000ULL;
    bool all = true;
    for (uint64_t i = 0; i < 600; i++) {
        all = all && vmm_map_4k(&s, base + i * 4096u, 0x100000 + i * 4096u,
                                (i & 1) ? VMM_PROT_X : VMM_PROT_W) == STATUS_OK;
    }
    CHECK(all && g_pool.live == 4);   /* PDPT, PD, 2 PTs */
    for (uint64_t i = 0; i < 600 && all; i++) {
        all = vmm_query(&s, base + i * 4096u, &q) == STATUS_OK && q.pa == 0x100000 + i * 4096u &&
              q.prot == ((i & 1) ? VMM_PROT_X : VMM_PROT_W);
    }
    CHECK(all);
    for (uint64_t i = 0; i < 600; i++) {
        all = all && vmm_unmap_4k(&s, base + i * 4096u, NULL) == STATUS_OK;
        if (i == 511) CHECK(g_pool.live == 3);   /* first PT freed as soon as it empties */
    }
    CHECK(all && g_pool.live == 0 && g_pool.bad_frees == 0 && tbl(PML4_PA)[384] == 0);

    free(g_pool.mem);
    printf("vmm_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail ? 1 : 0;
}
