/* pmm_test.c — hosted tests for pmm.c under ASan + UBSan.
 * "Physical" memory is a host buffer and hhdm is its address. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../pmm.h"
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

#define MiB      0x100000ULL
#define ARENA    (8u * MiB)
#define AVAIL    PMM_MEM_AVAILABLE
#define RESV     PMM_MEM_RESERVED

static uint8_t *g_arena;

static PmmConfig cfg(const PmmRegion *r, size_t nr, const PmmSpan *s, size_t ns, uint64_t max) {
    return (PmmConfig){ (uint64_t)(uintptr_t)g_arena, r, nr, s, ns, max };
}

static uint64_t count_usable(const Pmm *p) {
    uint64_t n = 0;
    for (uint64_t f = 0; f < p->nframes; f++) {
        n += pmm_is_usable(p, f * PMM_PAGE);
    }
    return n;
}

static void test_args(void) {
    Pmm p;
    PmmRegion r = { MiB, 7 * MiB, AVAIL };
    PmmConfig c = cfg(&r, 1, NULL, 0, ARENA);
    CHECK(pmm_init(NULL, &c) == STATUS_ERR_ARG);
    CHECK(pmm_init(&p, NULL) == STATUS_ERR_ARG);
    c.nregions = 0;
    CHECK(pmm_init(&p, &c) == STATUS_ERR_ARG);
    c = cfg(&r, 1, NULL, 1, ARENA);                 /* nreserved without array */
    CHECK(pmm_init(&p, &c) == STATUS_ERR_ARG);
    c = cfg(&r, 1, NULL, 0, 4096);
    CHECK(pmm_init(&p, &c) == STATUS_ERR_ARG);
    PmmRegion low = { 0x1000, 0x9E000, AVAIL };     /* only conventional memory */
    c = cfg(&low, 1, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_ERR_NOMEM);
    PmmRegion full = { MiB, MiB, AVAIL };
    PmmSpan all = { MiB, 2 * MiB };                 /* no room left for the bitmaps */
    c = cfg(&full, 1, &all, 1, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_ERR_NOMEM);

    /* An uninitialised (zeroed) Pmm hands out nothing and accepts nothing. */
    Pmm z = { 0 };
    CHECK(pmm_alloc(&z) == 0 && pmm_alloc(NULL) == 0);
    CHECK(pmm_free(&z, 0x200000) == STATUS_ERR_ARG && pmm_free(NULL, 0x200000) == STATUS_ERR_ARG);
    CHECK(!pmm_is_usable(&z, 0x200000) && !pmm_is_usable(NULL, 0x200000));
}

static void test_layout_alloc_free(void) {
    const PmmRegion r[] = {
        { 0, 0x9F000, AVAIL },                          /* below 1 MiB: never usable */
        { MiB, 7 * MiB, AVAIL },
        { 0x300000, 0x10000, RESV },                    /* hole inside available RAM */
        { 0x700000, 0x1001, PMM_MEM_ACPI_RECLAIM },     /* unaligned end: rounds outward */
        { UINT64_MAX - 0x1000, 0x4000, AVAIL },         /* wraps: clipped, harmless */
        { 0x200000, 0, AVAIL },                         /* zero length */
    };
    const PmmSpan s[] = {
        { MiB, 0x123456 },                              /* kernel image, unaligned end */
        { 0x200000, 0x210000 },                         /* boot module */
    };
    Pmm p;
    PmmConfig c = cfg(r, 6, s, 2, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.nframes == 2048 && p.nwords == 32);
    CHECK(p.bitmap_pa == 0x124000 && p.bitmap_bytes == 4096);    /* first gap after the kernel */
    /* 1792 frames in [1, 8) MiB - 36 kernel - 1 bitmap - 16 module - 16 hole - 2 ACPI */
    CHECK(p.usable_count == 1721 && p.free_count == 1721 && count_usable(&p) == 1721);

    CHECK(!pmm_is_usable(&p, 0) && !pmm_is_usable(&p, 0x9E000) && !pmm_is_usable(&p, 0xFF000));
    CHECK(!pmm_is_usable(&p, MiB) && !pmm_is_usable(&p, 0x123000) && !pmm_is_usable(&p, 0x124000));
    CHECK(pmm_is_usable(&p, 0x125000));
    CHECK(!pmm_is_usable(&p, 0x200000) && !pmm_is_usable(&p, 0x20F000) && pmm_is_usable(&p, 0x210000));
    CHECK(pmm_is_usable(&p, 0x2FF000) && !pmm_is_usable(&p, 0x300000) &&
          !pmm_is_usable(&p, 0x30F000) && pmm_is_usable(&p, 0x310000));
    CHECK(!pmm_is_usable(&p, 0x700000) && !pmm_is_usable(&p, 0x701000) && pmm_is_usable(&p, 0x702000));
    CHECK(pmm_is_usable(&p, 0x7FF000) && !pmm_is_usable(&p, ARENA) && !pmm_is_usable(&p, 0x125001));

    /* Frees that must be refused before anything is allocated. */
    CHECK(pmm_free(&p, 0x125000) == STATUS_ERR_CORRUPT);         /* already free */
    CHECK(pmm_free(&p, 0) == STATUS_ERR_PERM);
    CHECK(pmm_free(&p, MiB) == STATUS_ERR_PERM);                 /* kernel */
    CHECK(pmm_free(&p, 0x124000) == STATUS_ERR_PERM);            /* bitmap */
    CHECK(pmm_free(&p, 0x300000) == STATUS_ERR_PERM);            /* reserved hole */
    CHECK(pmm_free(&p, 0x701000) == STATUS_ERR_PERM);            /* ACPI */
    CHECK(pmm_free(&p, 0x125001) == STATUS_ERR_ARG);
    CHECK(pmm_free(&p, ARENA) == STATUS_ERR_ARG);
    CHECK(p.free_count == 1721);

    /* Allocate everything: lowest first, aligned, usable, never twice. */
    static bool seen[2048];
    memset(seen, 0, sizeof(seen));
    uint64_t n = 0, first = pmm_alloc(&p);
    CHECK(first == 0x125000);
    bool ok = true;
    for (uint64_t pa = first; pa != 0; pa = pmm_alloc(&p)) {
        uint64_t f = pa / PMM_PAGE;
        ok = ok && (pa & 0xFFFu) == 0 && f < 2048 && pmm_is_usable(&p, pa) && !seen[f];
        if (f < 2048) {
            seen[f] = true;
        }
        memset(g_arena + pa, 0xA5, PMM_PAGE);       /* would clobber the bitmap if handed out */
        n++;
    }
    CHECK(ok && n == 1721 && p.free_count == 0);
    CHECK(pmm_alloc(&p) == 0);

    /* Free one low frame, then force the search to start at the last word:
     * the allocator must wrap around and find it. */
    CHECK(pmm_free(&p, 0x125000) == STATUS_OK && p.free_count == 1);
    p.hint = p.nwords - 1;
    CHECK(pmm_alloc(&p) == 0x125000);
    p.hint = 999999;                                 /* stale hint out of range */
    CHECK(pmm_free(&p, 0x7FF000) == STATUS_OK && pmm_alloc(&p) == 0x7FF000);

    /* Free everything back; a second free of the same frame is a double free. */
    ok = true;
    for (uint64_t f = 0; f < 2048; f++) {
        if (seen[f]) {
            ok = ok && pmm_free(&p, f * PMM_PAGE) == STATUS_OK;
        }
    }
    CHECK(ok && p.free_count == 1721);
    CHECK(pmm_free(&p, 0x125000) == STATUS_ERR_CORRUPT && p.free_count == 1721);
    CHECK(pmm_free(&p, MiB) == STATUS_ERR_PERM);
    CHECK(pmm_alloc(&p) == 0x125000);               /* hint was lowered by the frees */
}

static void test_overlaps_and_placement(void) {
    Pmm p;
    /* A reserved region overlapping available RAM to the end of the address
     * space (length wraps): everything from 6 MiB up is reserved. */
    const PmmRegion r1[] = { { 0x600000, UINT64_MAX, RESV }, { MiB, 7 * MiB, AVAIL } };
    PmmConfig c = cfg(r1, 2, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.bitmap_pa == MiB && p.usable_count == 0x500 - 1 && count_usable(&p) == p.usable_count);
    CHECK(pmm_is_usable(&p, 0x5FF000) && !pmm_is_usable(&p, 0x600000));

    /* First available region is fully taken: the bitmaps go to the next one. */
    const PmmRegion r2[] = { { MiB, MiB, AVAIL }, { 4 * MiB, 4 * MiB, AVAIL } };
    const PmmSpan s2[] = { { MiB, 2 * MiB } };
    c = cfg(r2, 2, s2, 1, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.bitmap_pa == 4 * MiB && p.usable_count == 1024 - 1);

    /* Placement steps over a non-available region inside the available one. */
    const PmmRegion r3[] = { { MiB, 7 * MiB, AVAIL }, { MiB, 0x1800, RESV } };
    c = cfg(r3, 2, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.bitmap_pa == MiB + 0x2000 && p.usable_count == 0x700 - 2 - 1);

    /* Unaligned available region is aligned inward. */
    const PmmRegion r4[] = { { 0x100800, 0x103000, AVAIL } };     /* [0x100800, 0x203800) */
    c = cfg(r4, 1, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.nframes == 0x203 && p.bitmap_pa == 0x101000 && p.usable_count == 0x102 - 1);
    CHECK(!pmm_is_usable(&p, 0x100000) && pmm_is_usable(&p, 0x202000) && !pmm_is_usable(&p, 0x203000));

    /* max_pa clips tracking: frames at or above it do not exist. */
    const PmmRegion r5[] = { { MiB, 7 * MiB, AVAIL } };
    c = cfg(r5, 1, NULL, 0, 4 * MiB + 0x800);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.nframes == 1024 && p.usable_count == 0x300 - 1 && pmm_free(&p, 4 * MiB) == STATUS_ERR_ARG);

    /* A failed init leaves the previous state untouched. */
    uint64_t before = p.usable_count;
    const PmmRegion bad[] = { { 0, 0x9F000, AVAIL } };
    c = cfg(bad, 1, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_ERR_NOMEM && p.usable_count == before);
}

static void test_vmm_backed_by_pmm(void) {
    Pmm p;
    const PmmRegion r[] = { { MiB, 7 * MiB, AVAIL } };
    PmmConfig c = cfg(r, 1, NULL, 0, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK);
    uint64_t pml4 = pmm_alloc(&p);
    memset(g_arena + pml4, 0, PMM_PAGE);
    VmmSpace s = { pml4, (uint64_t)(uintptr_t)g_arena, pmm_vmm_alloc, pmm_vmm_free, NULL, &p };
    uint64_t data = pmm_alloc(&p);
    uint64_t free0 = p.free_count;
    const uint64_t va = 0xFFFFC00000010000ULL;
    CHECK(vmm_map_4k(&s, va, data, VMM_PROT_W) == STATUS_OK);
    CHECK(p.free_count == free0 - 3);                /* PDPT, PD, PT */
    VmmInfo qi;
    CHECK(vmm_query(&s, va, &qi) == STATUS_OK && qi.pa == data && qi.prot == VMM_PROT_W);
    uint64_t out = 0;
    CHECK(vmm_unmap_4k(&s, va, &out) == STATUS_OK && out == data);
    CHECK(p.free_count == free0 && p.bad_frees == 0);   /* owned tables went back to the PMM */
    CHECK(((uint64_t *)(void *)(g_arena + pml4))[384] == 0);

    /* Exhaust memory: a map that needs tables fails with no frame lost. */
    while (pmm_alloc(&p) != 0) {
    }
    CHECK(vmm_map_4k(&s, va, data, VMM_PROT_W) != STATUS_OK && p.free_count == 0);

    pmm_vmm_free(&p, 0x10000);                       /* below 1 MiB: rejected, counted */
    pmm_vmm_free(&p, data + 1);
    CHECK(p.bad_frees == 2);
    pmm_vmm_free(&p, data);
    pmm_vmm_free(&p, data);                          /* double free through the adapter */
    CHECK(p.bad_frees == 3 && p.free_count == 1);
}

static void test_contig(void) {
    const PmmRegion r[] = { { MiB, 7 * MiB, AVAIL }, { 0x300000, 0x10000, RESV } };
    const PmmSpan s[] = { { MiB, 0x123456 }, { 0x200000, 0x210000 } };
    Pmm p;
    PmmConfig c = cfg(r, 2, s, 2, ARENA);
    CHECK(pmm_init(&p, &c) == STATUS_OK && p.bitmap_pa == 0x124000);
    uint64_t total = p.free_count;
    CHECK(pmm_alloc_contig(&p, 0) == 0 && pmm_alloc_contig(&p, total + 1) == 0 &&
          pmm_alloc_contig(NULL, 1) == 0);

    /* Free runs: [0x125, 0x200), [0x210, 0x300), [0x310, 0x800) frames. */
    CHECK(pmm_alloc_contig(&p, 16) == 0x125000 && p.free_count == total - 16);
    CHECK(pmm_alloc_contig(&p, 0xC0) == 0x135000);           /* crosses several bitmap words */
    CHECK(pmm_alloc_contig(&p, 0x20) == 0x210000);           /* 0xB left before the module: skipped */
    CHECK(pmm_alloc_contig(&p, 0x4F0) == 0x310000);          /* exactly the last run */
    CHECK(pmm_alloc_contig(&p, 0xD1) == 0);                  /* 0xD0 left in [0x230, 0x300) */
    CHECK(p.free_count == 0xB + 0xD0);
    CHECK(pmm_alloc_contig(&p, 0xD0) == 0x230000 && pmm_alloc_contig(&p, 0xB) == 0x1F5000 &&
          p.free_count == 0);

    /* Free every other frame of the first run: plenty free, no pair adjacent. */
    for (uint64_t pa = 0x125000; pa < 0x135000; pa += 0x2000) {
        CHECK(pmm_free(&p, pa) == STATUS_OK);
    }
    CHECK(p.free_count == 8 && pmm_alloc_contig(&p, 2) == 0 && p.free_count == 8);
    CHECK(pmm_alloc_contig(&p, 1) == 0x125000);

    /* pmm_free_contig validates the whole range before changing anything. */
    CHECK(pmm_free_contig(&p, 0x2F8000, 0x10) == STATUS_ERR_PERM && p.free_count == 7);   /* hits the hole */
    CHECK(pmm_free_contig(&p, 0x125000, 4) == STATUS_ERR_CORRUPT && p.free_count == 7);   /* 0x127 is free */
    CHECK(pmm_free_contig(&p, 0x135001, 1) == STATUS_ERR_ARG);
    CHECK(pmm_free_contig(&p, 0x135000, 0) == STATUS_ERR_ARG);
    CHECK(pmm_free_contig(&p, 0x7FF000, 2) == STATUS_ERR_ARG);
    CHECK(pmm_free_contig(&p, 0x135000, UINT64_MAX) == STATUS_ERR_ARG);
    CHECK(pmm_free_contig(&p, 0x135000, 0xC0) == STATUS_OK && p.free_count == 7 + 0xC0);
    CHECK(pmm_free_contig(&p, 0x135000, 0xC0) == STATUS_ERR_CORRUPT);
    CHECK(pmm_alloc_contig(&p, 0xC0) == 0x135000);           /* the same run comes back */
}

/* ---------------- Multiboot memory maps ---------------- */
static uint8_t g_mb[64 * 1024];

static void w32(uint32_t off, uint32_t v) {
    memcpy(g_mb + off, &v, 4);
}
static void w64(uint32_t off, uint64_t v) {
    memcpy(g_mb + off, &v, 8);
}

static uint32_t mb1_build(uint32_t nentries, uint32_t esize_first) {
    memset(g_mb, 0, sizeof(g_mb));
    w32(0x1000, (1u << 3) | (1u << 6));
    w32(0x1000 + 20, 2);
    w32(0x1000 + 24, 0x2000);
    w32(0x2000, 0x10000);
    w32(0x2004, 0x18000);
    w32(0x2010, 0x20000);
    w32(0x2014, 0x20800);
    static const uint64_t ent[5][3] = {
        { 0, 0x9FC00, 1 }, { 0xF0000, 0x10000, 2 }, { MiB, 0x7EE0000, 1 },
        { 0xFFFC0000, 0x40000, 0 }, { 0x8000000, 0x1000, 5 },
    };
    uint32_t off = 0x3000;
    for (uint32_t i = 0; i < nentries; i++) {
        uint32_t size = i == 0 ? esize_first : 20u;
        w32(off, size);
        w64(off + 4, ent[i % 5][0]);
        w64(off + 12, ent[i % 5][1]);
        w32(off + 20, (uint32_t)ent[i % 5][2]);
        off += size + 4u;
    }
    w32(0x1000 + 44, off - 0x3000);
    w32(0x1000 + 48, 0x3000);
    return off - 0x3000;
}

static bool has_span(const PmmBootMap *m, uint64_t start, uint64_t end) {
    for (size_t i = 0; i < m->nreserved; i++) {
        if (m->reserved[i].start == start && m->reserved[i].end == end) {
            return true;
        }
    }
    return false;
}

static void test_mb1(void) {
    const DiscPhysView v = { g_mb, 0, sizeof(g_mb) };
    static PmmBootMap m;
    uint32_t len = mb1_build(5, 24);                 /* first entry larger than 20: size is honoured */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_OK);
    CHECK(m.nregions == 5);
    CHECK(m.regions[0].base == 0 && m.regions[0].length == 0x9FC00 && m.regions[0].type == AVAIL);
    CHECK(m.regions[1].type == RESV && m.regions[2].base == MiB && m.regions[2].type == AVAIL);
    CHECK(m.regions[3].type == RESV);                /* type 0 is not RAM */
    CHECK(m.regions[4].type == PMM_MEM_BAD);
    CHECK(m.nreserved == 5);
    CHECK(m.reserved[0].start == 0x1000 && m.reserved[0].end == 0x1078);
    CHECK(m.reserved[1].start == 0x2000 && m.reserved[1].end == 0x2020);
    CHECK(m.reserved[2].start == 0x10000 && m.reserved[2].end == 0x18000);
    CHECK(m.reserved[3].start == 0x20000 && m.reserved[3].end == 0x20800);
    CHECK(m.reserved[4].start == 0x3000 && m.reserved[4].end == 0x3000 + len);

    /* The parsed map drives pmm_init end to end. */
    Pmm p;
    uint8_t *saved = g_arena;
    g_arena = malloc(0x10000000);                    /* hhdm is never dereferenced beyond bitmaps */
    PmmConfig c = cfg(m.regions, m.nregions, m.reserved, m.nreserved, 0x10000000);
    CHECK(g_arena && pmm_init(&p, &c) == STATUS_OK);
    CHECK(p.nframes == 0x7FE0 && p.bitmap_pa == MiB && p.usable_count == 0x7EE0 - 2);   /* 8 KiB of bitmaps */
    free(g_arena);
    g_arena = saved;

    /* Everything the info block points to is reserved too. */
    mb1_build(5, 20);
    w32(0x1000, (1u << 2) | (1u << 3) | (1u << 5) | (1u << 6) | (1u << 9) | (1u << 10) | (1u << 11));
    memcpy(g_mb + 0x5000, "root=gpt", 9);
    w32(0x1000 + 16, 0x5000);
    memcpy(g_mb + 0x5100, "gpt.img", 8);
    w32(0x2008, 0x5100);                             /* module 1 string */
    memset(g_mb + 0x6000, 'A', 0x1800);
    w32(0x2018, 0x6000);                             /* module 2 string, unterminated */
    w32(0x1000 + 28, 3);
    w32(0x1000 + 32, 64);
    w32(0x1000 + 36, 0x8000);                        /* ELF section headers */
    memcpy(g_mb + 0x5200, "QEMU", 5);
    w32(0x1000 + 64, 0x5200);
    w32(0x1000 + 68, 0x9000);                        /* APM */
    w32(0x1000 + 72, 0x9100);
    w32(0x1000 + 76, 0);                             /* VBE mode info absent */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_OK);
    CHECK(has_span(&m, 0x5000, 0x5009) && has_span(&m, 0x5100, 0x5108) && has_span(&m, 0x5200, 0x5205));
    CHECK(has_span(&m, 0x6000, 0x7000));             /* unterminated: a full 4 KiB */
    CHECK(has_span(&m, 0x8000, 0x80C0) && has_span(&m, 0x9000, 0x9014) && has_span(&m, 0x9100, 0x9300));
    CHECK(m.nreserved == 12 && m.nregions == 5);

    mb1_build(5, 20);
    w32(0x1000, 1u << 3);                            /* no memory map */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb1_build(5, 16);                                /* entry too short */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb1_build(5, 20);
    w32(0x3000 + 4 * 24, 4000);                      /* last entry claims past the buffer */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb1_build(PMM_MAX_REGIONS + 1, 20);              /* never drop an entry */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_OVERFLOW);
    mb1_build(PMM_MAX_REGIONS, 20);
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_OK && m.nregions == PMM_MAX_REGIONS);
    mb1_build(5, 20);
    w32(0x1000 + 20, PMM_MAX_RESERVED + 1);          /* too many modules */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_OVERFLOW);
    mb1_build(5, 20);
    w32(0x1000 + 48, 0xFFF0);                        /* map outside the window */
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, sizeof(g_mb) - 8, &m) == STATUS_ERR_ARG);
    CHECK(pmm_parse_multiboot(&v, 0x12345678u, 0x1000, &m) == STATUS_ERR_ARG);
    CHECK(pmm_parse_multiboot(NULL, 0x2BADB002u, 0x1000, &m) == STATUS_ERR_ARG);
    CHECK(pmm_parse_multiboot(&v, 0x2BADB002u, 0x1000, NULL) == STATUS_ERR_ARG);
}

/* Multiboot 2 info at 0x1000: module tag, memory map tag, end tag. */
static uint32_t mb2_build(uint32_t nentries, uint32_t esz, bool with_map) {
    memset(g_mb, 0, sizeof(g_mb));
    uint32_t off = 0x1000 + 8;
    w32(off, 3);
    w32(off + 4, 20);
    w32(off + 8, 0x10000);
    w32(off + 12, 0x18000);
    memcpy(g_mb + off + 16, "gpt", 4);
    off += 24;
    if (with_map) {
        w32(off, 6);
        w32(off + 4, 16 + nentries * esz);
        w32(off + 8, esz);
        for (uint32_t i = 0; i < nentries; i++) {
            uint32_t e = off + 16 + i * esz;
            w64(e, i == 1 ? MiB : (uint64_t)i * 0x10000000);
            w64(e + 8, i == 1 ? 0x7EE0000 : 0x1000);
            w32(e + 16, i == 1 ? 1 : 2);
        }
        off += (16 + nentries * esz + 7u) & ~7u;
    }
    w32(off, 0);
    w32(off + 4, 8);
    off += 8;
    w32(0x1000, off - 0x1000);
    return off - 0x1000;
}

static void test_mb2(void) {
    const DiscPhysView v = { g_mb, 0, sizeof(g_mb) };
    static PmmBootMap m;
    uint32_t total = mb2_build(3, 24, true);
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_OK);
    CHECK(m.nregions == 3 && m.regions[1].base == MiB && m.regions[1].type == AVAIL &&
          m.regions[0].type == RESV);
    CHECK(m.nreserved == 2 && m.reserved[0].start == 0x1000 && m.reserved[0].end == 0x1000 + total);
    CHECK(m.reserved[1].start == 0x10000 && m.reserved[1].end == 0x18000);

    mb2_build(3, 32, true);                          /* larger entry size is honoured */
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_OK && m.nregions == 3 &&
          m.regions[1].length == 0x7EE0000);
    mb2_build(3, 24, false);
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb2_build(3, 20, true);                          /* entry size below 24 */
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb2_build(3, 24, true);
    w32(0x1000 + 8 + 4, 0x4000);                     /* module tag overruns total_size */
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_CORRUPT);
    mb2_build(PMM_MAX_REGIONS + 1, 24, true);
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_OVERFLOW);
    mb2_build(3, 24, true);
    w32(0x1000, 8);                                  /* total_size too small */
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_ARG);
    w32(0x1000, (1u << 20) + 8);                     /* total_size absurd */
    CHECK(pmm_parse_multiboot(&v, 0x36D76289u, 0x1000, &m) == STATUS_ERR_ARG);
}

int main(void) {
    g_arena = aligned_alloc(4096, ARENA);
    if (!g_arena) {
        return 2;
    }
    memset(g_arena, 0, ARENA);
    test_args();
    test_layout_alloc_free();
    test_overlaps_and_placement();
    test_vmm_backed_by_pmm();
    test_contig();
    test_mb1();
    test_mb2();
    free(g_arena);
    printf("pmm_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail ? 1 : 0;
}
