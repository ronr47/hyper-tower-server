/* blk_elf_test.c — hosted tests for blkdev.c and elf_load.c under ASan + UBSan.
 * "Physical" memory is a host arena managed by the real pmm.c, page tables are
 * built by the real vmm_wx.c, and the block device is a memory disk that
 * copies between the disk and arena frames. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../blkdev.h"
#include "../elf_load.h"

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

#define MiB    0x100000ULL
#define ARENA  (16u * MiB)
#define WIN    0xFFFFC00010000000ULL      /* load window: [WIN, WIN + 16 MiB) */
#define DISK_BYTES (4u * MiB)

static uint8_t *g_arena;
static Pmm g_p;
static VmmSpace g_s;

/* ---------------- memory disk ---------------- */
typedef struct {
    uint8_t *disk;
    uint32_t bs;
    uint64_t nblocks;
    int cmds;
    int fail_at;                 /* fail the Nth command (1-based), 0 = never */
    int bad_shape;               /* commands whose nframes did not fit count */
    uint32_t counts[64], nfs[64];
} MemDisk;

static StatusCode mem_rw(void *ctx, uint64_t lba, uint32_t count, const uint64_t *frames,
                         uint32_t nframes, bool write) {
    MemDisk *m = ctx;
    int n = m->cmds++;
    if (n < 64) {
        m->counts[n] = count;
        m->nfs[n] = nframes;
    }
    if (m->fail_at && m->cmds == m->fail_at) {
        return STATUS_ERR_HW_FAULT;
    }
    uint64_t bytes = (uint64_t)count * m->bs;
    if (nframes != (bytes + 4095u) / 4096u || lba + count > m->nblocks) {
        m->bad_shape++;
        return STATUS_ERR_ARG;
    }
    for (uint64_t b = 0; b < count; b++) {
        uint64_t off = b * m->bs;
        uint8_t *mem = g_arena + frames[off / 4096u] + off % 4096u;
        uint8_t *dsk = m->disk + (lba + b) * m->bs;
        if (write) {
            memcpy(dsk, mem, m->bs);
        } else {
            memcpy(mem, dsk, m->bs);
        }
    }
    return STATUS_OK;
}

static MemDisk g_md;
static BlkDev g_dev;

static void disk_reset(uint32_t bs, uint32_t max_frames) {
    memset(g_md.counts, 0, sizeof g_md.counts);
    g_md.bs = bs;
    g_md.nblocks = DISK_BYTES / bs;
    g_md.cmds = g_md.fail_at = g_md.bad_shape = 0;
    g_dev = (BlkDev){ mem_rw, &g_md, bs, g_md.nblocks, max_frames };
}

static uint8_t disk_pat(uint64_t off) {
    return (uint8_t)(off * 13u + (off >> 9) + 1u);
}

/* ---------------- block layer ---------------- */
static void test_blk_args(void) {
    disk_reset(512, 4);
    uint64_t f = pmm_alloc(&g_p);
    BlkDev d = g_dev;
    d.block_size = 1000;
    CHECK(blk_rw(&d, 0, 1, &f, 1, false) == STATUS_ERR_ARG);
    d.block_size = 8192;
    CHECK(blk_rw(&d, 0, 1, &f, 1, false) == STATUS_ERR_ARG);
    d = g_dev;
    d.max_frames = 0;
    CHECK(blk_rw(&d, 0, 1, &f, 1, false) == STATUS_ERR_ARG);
    d = g_dev;
    d.rw = NULL;
    CHECK(blk_rw(&d, 0, 1, &f, 1, false) == STATUS_ERR_ARG);
    CHECK(blk_rw(NULL, 0, 1, &f, 1, false) == STATUS_ERR_ARG);
    CHECK(blk_rw(&g_dev, 0, 0, &f, 1, false) == STATUS_ERR_ARG);            /* count 0 */
    CHECK(blk_rw(&g_dev, 0, 8, &f, 2, false) == STATUS_ERR_ARG);            /* one frame too many */
    CHECK(blk_rw(&g_dev, 0, 9, &f, 1, false) == STATUS_ERR_ARG);            /* one frame too few */
    CHECK(blk_rw(&g_dev, 0, 8, NULL, 1, false) == STATUS_ERR_ARG);
    CHECK(blk_rw(&g_dev, g_md.nblocks - 7, 8, &f, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(blk_rw(&g_dev, UINT64_MAX - 3, 8, &f, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(blk_rw(&g_dev, 0, UINT64_MAX, &f, 1, false) == STATUS_ERR_ARG);
    CHECK(g_md.cmds == 0);                                                  /* nothing reached the device */
    CHECK(blk_rw(&g_dev, g_md.nblocks - 8, 8, &f, 1, false) == STATUS_OK && g_md.cmds == 1);
    CHECK(blk_rw_contig(&g_dev, 0, 8, f + 8, false) == STATUS_ERR_ARG);     /* unaligned */
    CHECK(blk_rw_contig(&g_dev, 0, 8, 0, false) == STATUS_ERR_ARG);
    CHECK(blk_rw_contig(&g_dev, 0, 0, f, false) == STATUS_ERR_ARG);
    CHECK(pmm_free(&g_p, f) == STATUS_OK);
}

static void test_blk_chunking(void) {
    /* 50 blocks of 512 = 6.25 frames -> 7 frames; 3 frames per command. */
    disk_reset(512, 3);
    uint64_t fr[7];
    for (int i = 6; i >= 0; i--) {
        fr[i] = pmm_alloc(&g_p);                                            /* scattered, descending */
        memset(g_arena + fr[i], 0xEE, 4096);
    }
    CHECK(blk_rw(&g_dev, 100, 50, fr, 7, false) == STATUS_OK);
    CHECK(g_md.cmds == 3 && g_md.counts[0] == 24 && g_md.counts[1] == 24 && g_md.counts[2] == 2);
    CHECK(g_md.nfs[0] == 3 && g_md.nfs[1] == 3 && g_md.nfs[2] == 1 && g_md.bad_shape == 0);
    bool ok = true;
    for (uint64_t b = 0; b < 50 * 512; b++) {
        ok = ok && g_arena[fr[b / 4096] + b % 4096] == disk_pat(100 * 512 + b);
    }
    CHECK(ok);
    CHECK(g_arena[fr[6] + 1024] == 0xEE);                                   /* past the request: untouched */

    /* Write back a changed pattern, then a failing second command. */
    for (int i = 0; i < 7; i++) {
        memset(g_arena + fr[i], 0x5A + i, 4096);
    }
    CHECK(blk_rw(&g_dev, 2000, 50, fr, 7, true) == STATUS_OK);
    CHECK(g_md.disk[2000 * 512] == 0x5A && g_md.disk[2000 * 512 + 49 * 512] == 0x5A + 6);
    CHECK(g_md.disk[2050 * 512] == disk_pat(2050 * 512));                  /* block after: untouched */
    for (uint64_t b = 0; b < 50 * 512; b++) {
        g_md.disk[2000 * 512 + b] = disk_pat(2000 * 512 + b);
    }
    disk_reset(512, 3);
    g_md.fail_at = 2;
    CHECK(blk_rw(&g_dev, 0, 50, fr, 7, false) == STATUS_ERR_HW_FAULT && g_md.cmds == 2);

    /* 4 KiB blocks: one block per frame. */
    disk_reset(4096, 2);
    CHECK(blk_rw(&g_dev, 10, 5, fr, 5, false) == STATUS_OK && g_md.cmds == 3 && g_md.counts[2] == 1);
    CHECK(g_arena[fr[4] + 7] == disk_pat(14 * 4096 + 7));
    CHECK(blk_rw(&g_dev, 10, 5, fr, 4, false) == STATUS_ERR_ARG);
    for (int i = 0; i < 7; i++) {
        CHECK(pmm_free(&g_p, fr[i]) == STATUS_OK);
    }
}

static void test_blk_contig(void) {
    /* 1000 blocks = 125 frames: two 64-frame batches, 5 frames per command. */
    disk_reset(512, 5);
    uint64_t pa = pmm_alloc_contig(&g_p, 125);
    CHECK(pa != 0);
    CHECK(blk_rw_contig(&g_dev, 7, 1000, pa, false) == STATUS_OK);
    CHECK(g_md.cmds == 25 && g_md.bad_shape == 0);
    bool ok = true;
    for (uint64_t b = 0; b < 1000 * 512; b++) {
        ok = ok && g_arena[pa + b] == disk_pat(7 * 512 + b);
    }
    CHECK(ok);
    CHECK(blk_rw_contig(&g_dev, g_md.nblocks - 999, 1000, pa, false) == STATUS_ERR_OVERFLOW);
    CHECK(pmm_free_contig(&g_p, pa, 125) == STATUS_OK);
}

/* Same layout as tests/make_gpt_image.sh in bytes: 1 MiB ESP at 20 KiB,
 * partition 2 to the end of the usable range. */
static DiscGptInfo make_gpt(uint64_t nblocks, uint32_t bs) {
    DiscGptInfo g;
    memset(&g, 0, sizeof g);
    uint64_t k = bs / 512u;                           /* 512-byte units per block */
    uint64_t hdr = 34u / k + 1u;                      /* blocks of GPT at each end */
    g.total_lbas = nblocks;
    g.first_usable = hdr;
    g.last_usable = nblocks - hdr;
    g.used_count = g.recorded = 2;
    g.parts[0] = (DiscPartition){ { 0xA1 }, { 0x11 }, 40u / k, 2088u / k - 1u, 0 };
    g.parts[1] = (DiscPartition){ { 0xB2 }, { 0x22 }, 2088u / k, nblocks - hdr, 0 };
    return g;
}

static void test_partitions(void) {
    disk_reset(512, 4);
    DiscGptInfo g = make_gpt(g_md.nblocks, 512);
    BlkPart p;
    CHECK(blk_part_open(&p, &g_dev, &g, 1) == STATUS_OK && p.first_lba == 2088 &&
          p.nblocks == g_md.nblocks - 35 - 2088 + 1 && p.type_guid[0] == 0xB2 && p.unique_guid[0] == 0x22);
    CHECK(blk_part_open(&p, &g_dev, &g, 2) == STATUS_ERR_ARG);              /* index >= recorded */
    uint8_t t[16] = { 0xA1 };
    CHECK(blk_part_find_type(&p, &g_dev, &g, t) == STATUS_OK && p.first_lba == 40 && p.nblocks == 2048);
    t[0] = 0xC3;
    CHECK(blk_part_find_type(&p, &g_dev, &g, t) == STATUS_ERR_ARG);

    DiscGptInfo bad = g;
    bad.total_lbas = g_md.nblocks * 2;                                      /* GPT of another disk */
    CHECK(blk_part_open(&p, &g_dev, &bad, 1) == STATUS_ERR_ARG);
    bad = g;
    bad.parts[1].last_lba = g.last_usable + 1;                              /* into the backup GPT */
    CHECK(blk_part_open(&p, &g_dev, &bad, 1) == STATUS_ERR_CORRUPT);
    bad = g;
    bad.parts[0].first_lba = 20;                                            /* over the primary GPT */
    CHECK(blk_part_open(&p, &g_dev, &bad, 0) == STATUS_ERR_CORRUPT);
    bad = g;
    bad.parts[0].first_lba = 3000;                                          /* first > last */
    CHECK(blk_part_open(&p, &g_dev, &bad, 0) == STATUS_ERR_CORRUPT);

    /* Relative addressing, and nothing outside the partition. */
    CHECK(blk_part_open(&p, &g_dev, &g, 0) == STATUS_OK);
    uint64_t f = pmm_alloc(&g_p);
    CHECK(blk_part_rw(&p, 3, 8, &f, 1, false) == STATUS_OK && g_arena[f] == disk_pat(43 * 512));
    CHECK(blk_part_rw(&p, 2040, 8, &f, 1, false) == STATUS_OK);             /* last 8 blocks */
    int before = g_md.cmds;
    CHECK(blk_part_rw(&p, 2041, 8, &f, 1, false) == STATUS_ERR_OVERFLOW);   /* one block into part 2 */
    CHECK(blk_part_rw_contig(&p, 2048, 1, f, false) == STATUS_ERR_OVERFLOW);
    CHECK(blk_part_rw(&p, UINT64_MAX, 1, &f, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(g_md.cmds == before);
    CHECK(pmm_free(&g_p, f) == STATUS_OK);
}

static void test_adapters(void) {
    BlkDev d;
    AhciPort ap;
    memset(&ap, 0, sizeof ap);
    CHECK(blk_from_ahci(&d, &ap) == STATUS_ERR_ARG);                        /* no IDENTIFY yet */
    ap.sectors = 8192;
    ap.started = true;
    CHECK(blk_from_ahci(&d, &ap) == STATUS_OK && d.block_size == 512 && d.nblocks == 8192 &&
          d.max_frames == AHCI_MAX_PRDT && d.ctx == &ap);
    NvmeCtrl nc;
    memset(&nc, 0, sizeof nc);
    nc.nsze = 1000;
    nc.lba_size = 4096;
    nc.max_xfer = 256u * 1024u;
    CHECK(blk_from_nvme(&d, &nc) == STATUS_ERR_ARG);                        /* not ready */
    nc.ready = true;
    CHECK(blk_from_nvme(&d, &nc) == STATUS_OK && d.block_size == 4096 && d.max_frames == 64);
    nc.max_xfer = 8192;
    CHECK(blk_from_nvme(&d, &nc) == STATUS_OK && d.max_frames == 2);
}

/* ---------------- ELF images ---------------- */
typedef struct {
    uint32_t type, flags;
    uint64_t off, va, filesz, memsz;
} Ph;

typedef struct {
    uint16_t etype, machine;
    uint64_t entry, phoff;
    uint8_t magic0;
} Eh;

static const Eh EH_OK = { 2, 62, WIN + 0x10, 64, 0x7F };

static void put16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }
static void put32(uint8_t *p, uint32_t v) { put16(p, (uint16_t)v); put16(p + 2, (uint16_t)(v >> 16)); }
static void put64(uint8_t *p, uint64_t v) { put32(p, (uint32_t)v); put32(p + 4, (uint32_t)(v >> 32)); }

static uint8_t file_pat(uint64_t off) {
    return (uint8_t)(off * 7u + 3u);
}

/* Write an image at the start of partition `p`: header, program headers, and
 * file_pat bytes for every segment's file range. */
static void write_image(const BlkPart *p, const Eh *eh, const Ph *ph, uint16_t n) {
    uint8_t *img = g_md.disk + p->first_lba * g_md.bs;
    memset(img, 0, 64 * 1024);
    for (uint16_t i = 0; i < n; i++) {
        for (uint64_t b = 0; b < ph[i].filesz && ph[i].off + b < 64 * 1024; b++) {
            img[ph[i].off + b] = file_pat(ph[i].off + b);
        }
    }
    memcpy(img, "\x7F" "ELF", 4);
    img[0] = eh->magic0;
    img[4] = 2;
    img[5] = 1;
    img[6] = 1;
    put16(img + 16, eh->etype);
    put16(img + 18, eh->machine);
    put32(img + 20, 1);
    put64(img + 24, eh->entry);
    put64(img + 32, eh->phoff);
    put16(img + 52, 64);
    put16(img + 54, 56);
    put16(img + 56, n);
    for (uint16_t i = 0; i < n; i++) {
        uint8_t *q = img + eh->phoff + i * 56u;
        if (eh->phoff + i * 56u + 56u > 64 * 1024) {
            break;
        }
        put32(q, ph[i].type);
        put32(q + 4, ph[i].flags);
        put64(q + 8, ph[i].off);
        put64(q + 16, ph[i].va);
        put64(q + 32, ph[i].filesz);
        put64(q + 40, ph[i].memsz);
    }
}

enum { R = 4, W = 2, X = 1 };

/* text: 2 pages RX; rodata: 1 page R; data: starts mid-page, 0x200 file bytes
 * then .bss across three pages. */
static const Ph GOOD[3] = {
    { 1, R | X, 0x1000, WIN + 0x0000, 0x1800, 0x1800 },
    { 1, R,     0x3000, WIN + 0x2000, 0x100,  0x100 },
    { 1, R | W, 0x4000, WIN + 0x3080, 0x200,  0x2400 },
};

static ElfImage g_img;

static ElfLoadEnv env(void) {
    return (ElfLoadEnv){ &g_s, &g_p, (uint64_t)(uintptr_t)g_arena, WIN, WIN + 16 * MiB, 1 * MiB };
}

static bool window_empty(void) {
    VmmInfo qi;
    for (uint64_t va = WIN; va < WIN + 0x10000; va += 4096) {
        if (vmm_query(&g_s, va, &qi) == STATUS_OK) {
            return false;
        }
    }
    return ((uint64_t *)(void *)(g_arena + g_s.pml4_pa))[384] == 0;
}

/* Every byte of every page equals the file byte or zero (bss / gaps). */
static bool contents_ok(const ElfImage *img, const Ph *ph, int n) {
    for (uint32_t i = 0; i < img->npages; i++) {
        const uint8_t *pg = g_arena + img->pages[i].pa;
        for (uint64_t b = 0; b < 4096; b++) {
            uint64_t va = img->pages[i].va + b;
            uint8_t want = 0;
            for (int k = 0; k < n; k++) {
                if (ph[k].type == 1 && va >= ph[k].va && va - ph[k].va < ph[k].filesz) {
                    want = file_pat(ph[k].off + (va - ph[k].va));
                }
            }
            if (pg[b] != want) {
                return false;
            }
        }
    }
    return true;
}

static BlkPart g_part;

/* Load must fail with `want`, leaving no mapping and no frame behind. */
static void expect_fail(const Eh *eh, const Ph *ph, uint16_t n, StatusCode want, int line) {
    write_image(&g_part, eh, ph, n);
    uint64_t free0 = g_p.free_count;
    ElfLoadEnv e = env();
    StatusCode rc = elf_load_part(&e, &g_part, &g_img);
    if (rc != want || g_p.free_count != free0 || g_img.npages != 0 || !window_empty()) {
        g_fail++;
        fprintf(stderr, "FAIL line %d: rc=%d want=%d leaked=%lld\n", line, rc, want,
                (long long)free0 - (long long)g_p.free_count);
    } else {
        g_pass++;
    }
}

static void test_elf_good(uint32_t bs) {
    disk_reset(bs, 4);
    DiscGptInfo g = make_gpt(g_md.nblocks, bs);
    CHECK(blk_part_open(&g_part, &g_dev, &g, 1) == STATUS_OK);
    write_image(&g_part, &EH_OK, GOOD, 3);
    uint64_t free0 = g_p.free_count;
    ElfLoadEnv e = env();
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_OK);
    CHECK(g_img.npages == 6 && g_img.entry == WIN + 0x10 && g_img.va_lo == WIN && g_img.va_hi == WIN + 0x6000);
    CHECK(g_p.free_count == free0 - 6 - 3);                                 /* pages + PDPT/PD/PT */
    const uint32_t want_prot[6] = { VMM_PROT_X, VMM_PROT_X, VMM_PROT_R, VMM_PROT_W, VMM_PROT_W, VMM_PROT_W };
    bool ok = true;
    for (uint32_t i = 0; i < 6; i++) {
        VmmInfo qi;
        uint64_t va = WIN + i * 0x1000ULL;
        uint32_t k = 0;
        while (k < g_img.npages && g_img.pages[k].va != va) {
            k++;
        }
        ok = ok && k < g_img.npages && vmm_query(&g_s, va, &qi) == STATUS_OK && qi.pa == g_img.pages[k].pa &&
             qi.prot == want_prot[i] && g_img.pages[k].prot == want_prot[i];
    }
    CHECK(ok);
    CHECK(contents_ok(&g_img, GOOD, 3));                                    /* bss zero over 0xAA poison */
    CHECK(elf_unload(&e, &g_img) == STATUS_OK && g_img.npages == 0);
    CHECK(g_p.free_count == free0 && g_p.bad_frees == 0 && window_empty());
}

static void test_elf_refusals(void) {
    disk_reset(512, 4);
    DiscGptInfo g = make_gpt(g_md.nblocks, 512);
    CHECK(blk_part_open(&g_part, &g_dev, &g, 1) == STATUS_OK);
    Ph ph[3];
    Eh eh;

#define VARIANT(stmt, want)                                                    \
    do {                                                                       \
        memcpy(ph, GOOD, sizeof ph);                                           \
        eh = EH_OK;                                                            \
        stmt;                                                                  \
        expect_fail(&eh, ph, 3, want, __LINE__);                               \
    } while (0)

    VARIANT(ph[2].flags = R | W | X, STATUS_ERR_PERM);                      /* W+X */
    VARIANT(ph[2].va = WIN + 0x1900; ph[2].memsz = 0x200, STATUS_ERR_PERM);                      /* RW data in the RX page */
    VARIANT(ph[1].va = WIN + 0x1800, STATUS_ERR_PERM);                      /* R data in the RX page */
    VARIANT(ph[0].va = WIN - 0x1000; eh.entry = WIN - 0x1000, STATUS_ERR_ARG);   /* below window */
    VARIANT(ph[2].va = WIN + 16 * MiB - 0x1000, STATUS_ERR_ARG);            /* runs past window */
    VARIANT(ph[2].va = UINT64_MAX - 0x100, STATUS_ERR_ARG);                 /* va + memsz wraps */
    VARIANT(ph[1].va = WIN + 0x1000, STATUS_ERR_ARG);                       /* overlaps text */
    VARIANT(ph[2].filesz = 0x2500, STATUS_ERR_ARG);                         /* filesz > memsz */
    VARIANT(ph[2].off = g_part.nblocks * 512 - 0x100, STATUS_ERR_ARG);      /* past the partition */
    VARIANT(ph[2].off = 1 * MiB - 0x100, STATUS_ERR_ARG);                   /* past max_file_bytes */
    VARIANT(ph[2].off = UINT64_MAX - 0x10, STATUS_ERR_ARG);                 /* off + filesz wraps */
    VARIANT(eh.magic0 = 0x7E, STATUS_ERR_CORRUPT);
    VARIANT(eh.etype = 3, STATUS_ERR_CORRUPT);                              /* ET_DYN */
    VARIANT(eh.machine = 3, STATUS_ERR_CORRUPT);                            /* i386 */
    VARIANT(eh.phoff = 4096 - 100, STATUS_ERR_CORRUPT);                     /* headers past 4 KiB */
    VARIANT(eh.phoff = 8, STATUS_ERR_CORRUPT);                              /* inside the ELF header */
    VARIANT(ph[1].type = 3, STATUS_ERR_ARG);                                /* PT_INTERP */
    VARIANT(ph[1].type = 2, STATUS_ERR_ARG);                                /* PT_DYNAMIC */
    VARIANT(ph[1].type = 7, STATUS_ERR_ARG);                                /* PT_TLS */
    VARIANT(eh.entry = WIN + 0x3100, STATUS_ERR_ARG);                       /* entry in data */
    VARIANT(eh.entry = WIN + 0x1800, STATUS_ERR_ARG);                       /* just past text */
    VARIANT(ph[0].type = ph[1].type = ph[2].type = 4, STATUS_ERR_CORRUPT);  /* no PT_LOAD */
    VARIANT(ph[2].memsz = 300 * 4096, STATUS_ERR_OVERFLOW);                 /* > ELF_MAX_PAGES */
#undef VARIANT

    expect_fail(&EH_OK, GOOD, 0, STATUS_ERR_CORRUPT, __LINE__);             /* phnum 0 */
    Ph many[17];
    for (int i = 0; i < 17; i++) {
        many[i] = (Ph){ 1, R, 0x1000, WIN + (uint64_t)i * 0x1000, 0x10, 0x10 };
    }
    many[0].flags = R | X;
    expect_fail(&EH_OK, many, 17, STATUS_ERR_OVERFLOW, __LINE__);

    /* Accepted edge cases. */
    ElfLoadEnv e = env();
    uint64_t free0 = g_p.free_count;
    Ph shared[4];
    memcpy(shared, GOOD, sizeof GOOD);
    shared[3] = (Ph){ 1, R, 0x3800, WIN + 0x2400, 0x80, 0x80 };             /* second R segment, same page */
    write_image(&g_part, &EH_OK, shared, 4);
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_OK && g_img.npages == 6 && contents_ok(&g_img, shared, 4));
    CHECK(elf_unload(&e, &g_img) == STATUS_OK && g_p.free_count == free0);
    Ph bss_only[2] = { GOOD[0], { 1, R | W, 0xFFFFFFFF0000ULL, WIN + 0x8000, 0, 0x1000 } };
    write_image(&g_part, &EH_OK, bss_only, 2);
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_OK && g_img.npages == 3 && contents_ok(&g_img, bss_only, 2));
    CHECK(elf_unload(&e, &g_img) == STATUS_OK && g_p.free_count == free0 && window_empty());
}

static void test_elf_rollback(void) {
    disk_reset(512, 4);
    DiscGptInfo g = make_gpt(g_md.nblocks, 512);
    CHECK(blk_part_open(&g_part, &g_dev, &g, 1) == STATUS_OK);
    ElfLoadEnv e = env();

    /* A page of the image is already mapped: map fails part-way, the other
     * mapping is left alone, everything the loader took is returned. */
    uint64_t free0 = g_p.free_count;
    uint64_t other = pmm_alloc(&g_p);
    CHECK(vmm_map_4k(&g_s, WIN + 0x4000, other, VMM_PROT_W) == STATUS_OK);
    uint64_t free1 = g_p.free_count;
    write_image(&g_part, &EH_OK, GOOD, 3);
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_ERR_MAP && g_img.npages == 0);
    VmmInfo qi;
    CHECK(vmm_query(&g_s, WIN + 0x4000, &qi) == STATUS_OK && qi.pa == other);
    CHECK(vmm_query(&g_s, WIN, &qi) != STATUS_OK && g_p.free_count == free1);
    CHECK(vmm_unmap_4k(&g_s, WIN + 0x4000, NULL) == STATUS_OK && pmm_free(&g_p, other) == STATUS_OK);
    CHECK(g_p.free_count == free0 && window_empty());

    /* Device error on the segment read (command 2; command 1 is the header). */
    g_md.cmds = 0;
    g_md.fail_at = 2;
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_ERR_HW_FAULT && g_p.free_count == free0 && window_empty());
    g_md.fail_at = 1;
    g_md.cmds = 0;
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_ERR_HW_FAULT && g_p.free_count == free0);
    g_md.fail_at = 0;

    /* Out of memory at every point of the load: nothing lost each time. */
    uint64_t *held = malloc(sizeof(uint64_t) * 4096);
    bool ok = held != NULL;
    int ok_seen = 0;
    for (uint64_t keep = 0; ok && keep < 16; keep++) {
        uint64_t n = 0;
        while (g_p.free_count > keep) {
            held[n++] = pmm_alloc(&g_p);
        }
        StatusCode rc = elf_load_part(&e, &g_part, &g_img);
        ok = ok && (rc == STATUS_OK || (rc == STATUS_ERR_NOMEM && g_p.free_count == keep));
        ok_seen += rc == STATUS_OK;
        if (rc == STATUS_OK) {
            ok = ok && elf_unload(&e, &g_img) == STATUS_OK && g_p.free_count == keep;
        }
        while (n) {
            StatusCode fr = pmm_free(&g_p, held[--n]);
            ok = ok && fr == STATUS_OK;
        }
    }
    free(held);
    CHECK(ok_seen > 0 && ok_seen < 16);                     /* both outcomes were exercised */
    CHECK(ok && g_p.free_count == free0 && g_p.bad_frees == 0 && window_empty());

    /* elf_unload refuses to free a frame that is no longer the one mapped. */
    CHECK(elf_load_part(&e, &g_part, &g_img) == STATUS_OK);
    uint64_t orig = 0, swap = pmm_alloc(&g_p);
    CHECK(vmm_unmap_4k(&g_s, WIN + 0x2000, &orig) == STATUS_OK &&
          vmm_map_4k(&g_s, WIN + 0x2000, swap, VMM_PROT_R) == STATUS_OK);
    CHECK(elf_unload(&e, &g_img) == STATUS_ERR_CORRUPT && g_img.npages == 0);
    CHECK(pmm_free(&g_p, orig) == STATUS_OK && pmm_free(&g_p, swap) == STATUS_OK);
    CHECK(g_p.free_count == free0 && window_empty());

    /* Environment and partition checks. */
    ElfLoadEnv bad = e;
    bad.va_max = bad.va_min;
    CHECK(elf_load_part(&bad, &g_part, &g_img) == STATUS_ERR_ARG);
    bad = e;
    bad.va_min += 8;
    CHECK(elf_load_part(&bad, &g_part, &g_img) == STATUS_ERR_ARG);
    bad = e;
    bad.max_file_bytes = 100;
    CHECK(elf_load_part(&bad, &g_part, &g_img) == STATUS_ERR_ARG);
    BlkPart tiny = g_part;
    tiny.nblocks = 7;                                                       /* < 4 KiB */
    CHECK(elf_load_part(&e, &tiny, &g_img) == STATUS_ERR_ARG);
    CHECK(g_p.free_count == free0);
}

int main(void) {
    g_arena = aligned_alloc(4096, ARENA);
    g_md.disk = malloc(DISK_BYTES);
    if (!g_arena || !g_md.disk) {
        fprintf(stderr, "allocation failed\n");
        return 1;
    }
    memset(g_arena, 0, ARENA);
    for (uint64_t i = 0; i < DISK_BYTES; i++) {
        g_md.disk[i] = disk_pat(i);
    }
    const PmmRegion r[] = { { MiB, ARENA - MiB, PMM_MEM_AVAILABLE } };
    const PmmConfig c = { (uint64_t)(uintptr_t)g_arena, r, 1, NULL, 0, ARENA };
    if (pmm_init(&g_p, &c) != STATUS_OK) {
        fprintf(stderr, "pmm_init failed\n");
        return 1;
    }
    /* Poison every free frame so unzeroed memory shows up. */
    uint64_t n = 0, *all = malloc(sizeof(uint64_t) * (ARENA / 4096));
    while (all && (all[n] = pmm_alloc(&g_p)) != 0) {
        memset(g_arena + all[n++], 0xAA, 4096);
    }
    while (n) {
        (void)pmm_free(&g_p, all[--n]);
    }
    free(all);
    uint64_t pml4 = pmm_alloc(&g_p);
    memset(g_arena + pml4, 0, 4096);
    g_s = (VmmSpace){ pml4, (uint64_t)(uintptr_t)g_arena, pmm_vmm_alloc, pmm_vmm_free, NULL, &g_p };

    test_blk_args();
    test_blk_chunking();
    test_blk_contig();
    test_partitions();
    test_adapters();
    test_elf_good(512);
    test_elf_good(4096);
    test_elf_refusals();
    test_elf_rollback();

    free(g_md.disk);
    free(g_arena);
    printf("blk_elf_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail != 0;
}
