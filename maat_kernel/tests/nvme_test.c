/* nvme_test.c — hosted tests for nvme.c against a fake controller under ASan + UBSan.
 *
 * "Physical" memory is a host arena (hhdm = its address). The fake controller
 * acts on register writes like hardware: CC.EN brings it ready, a SQ doorbell
 * makes it fetch and execute every new SQE from the arena and post a CQE with
 * the right phase tag, so the driver's real queue handling is exercised. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../nvme.h"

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

#define ARENA_SZ  (2u << 20)
#define DISK_BLK  2048u                 /* 512-byte blocks: 1 MiB */

typedef struct {
    bool exists;
    uint64_t base;
    uint16_t depth, head, tail;         /* SQ: head = next to fetch; CQ: tail = next to post */
    uint8_t phase;
    uint16_t cqid;
} FQ;

typedef struct {
    uint8_t *arena;
    uint32_t regs[0x1000 / 4];
    uint32_t dstrd;
    uint64_t cap;
    uint8_t disk[DISK_BLK * 512u];
    uint32_t lbads, ms, nn, mdts;
    FQ sq[2], cq[2];
    unsigned io_cmds, admin_cmds, violations, disables, deletes;
    bool cfs_on_enable, never_ready, hang, wrong_cid, csts_stuck;
    uint16_t fail_status;               /* next I/O completes with this status field */
    uint32_t last_nlb, last_prp_pages;
} Fake;

static Fake g;

static uint32_t rd32m(uint64_t pa) {
    uint32_t v;
    memcpy(&v, g.arena + pa, 4);
    return v;
}
static uint64_t rd64m(uint64_t pa) {
    return rd32m(pa) | ((uint64_t)rd32m(pa + 4) << 32);
}
static void wr32m(uint64_t pa, uint32_t v) {
    memcpy(g.arena + pa, &v, 4);
}
static bool in_arena(uint64_t pa, uint64_t len) {
    return pa < ARENA_SZ && len <= ARENA_SZ - pa;
}

static void post(uint16_t sqid, uint16_t cid, uint16_t status, uint32_t dw0) {
    FQ *cq = &g.cq[g.sq[sqid].cqid];
    uint64_t e = cq->base + (uint64_t)cq->tail * 16u;
    if (g.wrong_cid) {
        g.wrong_cid = false;
        cid = (uint16_t)(cid + 1u);
    }
    wr32m(e, dw0);
    wr32m(e + 4, 0);
    wr32m(e + 8, g.sq[sqid].head | ((uint32_t)sqid << 16));
    wr32m(e + 12, cid | ((uint32_t)cq->phase << 16) | ((uint32_t)status << 17));
    cq->tail = (uint16_t)((cq->tail + 1u) % cq->depth);
    if (cq->tail == 0) {
        cq->phase ^= 1u;
    }
}

static void identify(uint64_t buf, uint32_t nsid, uint32_t cns, uint16_t *status) {
    if (!in_arena(buf, 4096)) {
        g.violations++;
        return;
    }
    uint8_t *b = g.arena + buf;
    memset(b, 0, 4096);
    if (cns == 1) {
        memcpy(b + 24, "MAAT FAKE NVME                          ", 40);
        b[77] = (uint8_t)g.mdts;
        memcpy(b + 516, &g.nn, 4);
    } else if (cns == 0 && nsid == 1 && g.nn >= 1) {
        uint64_t nsze = (uint64_t)DISK_BLK * 512u >> g.lbads;
        memcpy(b, &nsze, 8);
        memcpy(b + 8, &nsze, 8);
        b[26] = 1;                                      /* format index 1 */
        uint32_t lbaf = g.ms | (g.lbads << 16);
        memcpy(b + 128 + 4, &lbaf, 4);
    } else {
        *status = 0x0B;                                 /* invalid namespace */
    }
}

/* Gather the page list a command describes with PRP1/PRP2. */
static uint32_t prp_pages(uint64_t prp1, uint64_t prp2, uint32_t bytes, uint64_t *pages) {
    uint32_t n = (bytes + 4095u) / 4096u;
    if ((prp1 & 4095u) || n == 0 || n > 512) {
        return 0;
    }
    pages[0] = prp1;
    if (n == 2) {
        pages[1] = prp2;
    } else if (n > 2) {
        if ((prp2 & 4095u) || !in_arena(prp2, (n - 1u) * 8u)) {
            return 0;
        }
        for (uint32_t i = 1; i < n; i++) {
            pages[i] = rd64m(prp2 + (i - 1u) * 8u);
        }
    }
    for (uint32_t i = 0; i < n; i++) {
        if ((pages[i] & 4095u) || !in_arena(pages[i], 4096)) {
            return 0;
        }
    }
    return n;
}

static void exec_admin(const uint32_t *c, uint16_t *status) {
    uint8_t opc = (uint8_t)c[0];
    uint64_t prp1 = c[6] | ((uint64_t)c[7] << 32);
    uint16_t qid = (uint16_t)c[10], qsize = (uint16_t)((c[10] >> 16) + 1u);
    g.admin_cmds++;
    switch (opc) {
    case NVME_ADM_IDENTIFY:
        identify(prp1, c[1], c[10] & 0xFFu, status);
        break;
    case NVME_ADM_CREATE_CQ:
        if (qid != 1 || g.cq[1].exists || !(c[11] & 1u) || qsize > (g.cap & 0xFFFFu) + 1u ||
            (prp1 & 4095u)) {
            *status = 0x101;                            /* invalid queue identifier */
        } else {
            g.cq[1] = (FQ){ true, prp1, qsize, 0, 0, 1, 0 };
        }
        break;
    case NVME_ADM_CREATE_SQ:
        if (qid != 1 || !g.cq[(c[11] >> 16) & 1u].exists || (c[11] >> 16) != 1 || !(c[11] & 1u) ||
            (prp1 & 4095u)) {
            *status = 0x100;                            /* completion queue invalid */
        } else {
            g.sq[1] = (FQ){ true, prp1, qsize, 0, 0, 0, 1 };
        }
        break;
    case NVME_ADM_DELETE_SQ:
        g.sq[1].exists = false;
        g.deletes++;
        break;
    case NVME_ADM_DELETE_CQ:
        if (g.sq[1].exists) {
            *status = 0x10C;                            /* invalid queue deletion */
        } else {
            g.cq[1].exists = false;
            g.deletes++;
        }
        break;
    default:
        *status = 0x01;                                 /* invalid opcode */
    }
}

static void exec_io(const uint32_t *c, uint16_t *status) {
    uint8_t opc = (uint8_t)c[0];
    g.io_cmds++;
    if (g.fail_status) {
        *status = g.fail_status;
        g.fail_status = 0;
        return;
    }
    if (c[1] != 1) {
        *status = 0x0B;
        return;
    }
    if (opc == NVME_IO_FLUSH) {
        return;
    }
    if (opc != NVME_IO_READ && opc != NVME_IO_WRITE) {
        *status = 0x01;
        return;
    }
    uint64_t lba = c[10] | ((uint64_t)c[11] << 32);
    uint32_t nlb = (c[12] & 0xFFFFu) + 1u;
    uint32_t bs = 1u << g.lbads;
    g.last_nlb = nlb;
    if (lba + nlb > (uint64_t)DISK_BLK * 512u / bs) {
        *status = 0x80;                                 /* LBA out of range */
        return;
    }
    uint64_t pages[512];
    uint32_t bytes = nlb * bs;
    uint32_t n = prp_pages(c[6] | ((uint64_t)c[7] << 32), c[8] | ((uint64_t)c[9] << 32), bytes, pages);
    g.last_prp_pages = n;
    if (n == 0) {
        g.violations++;
        *status = 0x13;                                 /* PRP offset invalid */
        return;
    }
    uint8_t *d = g.disk + lba * bs;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t len = bytes - i * 4096u < 4096u ? bytes - i * 4096u : 4096u;
        if (opc == NVME_IO_WRITE) {
            memcpy(d + i * 4096u, g.arena + pages[i], len);
        } else {
            memcpy(g.arena + pages[i], d + i * 4096u, len);
        }
    }
}

static void doorbell_sq(uint16_t qid, uint32_t tail) {
    FQ *sq = &g.sq[qid];
    if (!sq->exists || tail >= sq->depth) {
        g.violations++;
        return;
    }
    sq->tail = (uint16_t)tail;
    if (g.hang) {
        return;
    }
    while (sq->head != sq->tail) {
        uint32_t c[16];
        memcpy(c, g.arena + sq->base + (uint64_t)sq->head * 64u, 64);
        sq->head = (uint16_t)((sq->head + 1u) % sq->depth);
        uint16_t status = 0;
        if (qid == 0) {
            exec_admin(c, &status);
        } else {
            exec_io(c, &status);
        }
        post(qid, (uint16_t)(c[0] >> 16), status, 0);
    }
}

static uint32_t fake_rd(void *ctx, uint32_t off) {
    (void)ctx;
    if (off == NVME_CAP) {
        return (uint32_t)g.cap;
    }
    if (off == NVME_CAP + 4) {
        return (uint32_t)(g.cap >> 32);
    }
    return g.regs[off / 4];
}

static void fake_wr(void *ctx, uint32_t off, uint32_t v) {
    (void)ctx;
    uint32_t stride = 4u << g.dstrd;
    if (off >= NVME_DOORBELL) {
        uint32_t idx = (off - NVME_DOORBELL) / stride;
        if ((off - NVME_DOORBELL) % stride || idx > 3) {
            g.violations++;
            return;
        }
        if (idx % 2 == 0) {
            doorbell_sq((uint16_t)(idx / 2), v);
        } else if (!g.cq[idx / 2].exists || v >= g.cq[idx / 2].depth) {
            g.violations++;
        }
        return;
    }
    uint32_t old = g.regs[off / 4];
    g.regs[off / 4] = v;
    if (off != NVME_CC) {
        if (old != v && (g.regs[NVME_CC / 4] & NVME_CC_EN) &&
            (off == NVME_AQA || (off >= NVME_ASQ && off < NVME_ACQ + 8))) {
            g.violations++;                             /* admin queue changed while enabled */
        }
        return;
    }
    uint32_t *csts = &g.regs[NVME_CSTS / 4];
    if ((v & NVME_CC_EN) && !(old & NVME_CC_EN)) {
        uint32_t aqa = g.regs[NVME_AQA / 4];
        uint64_t asq = g.regs[NVME_ASQ / 4] | ((uint64_t)g.regs[NVME_ASQ / 4 + 1] << 32);
        uint64_t acq = g.regs[NVME_ACQ / 4] | ((uint64_t)g.regs[NVME_ACQ / 4 + 1] << 32);
        if ((asq & 4095u) || (acq & 4095u) || ((v >> 16) & 0xFu) != 6 || ((v >> 20) & 0xFu) != 4 ||
            ((v >> 7) & 0xFu) != 0 || ((v >> 4) & 7u) != 0) {
            g.violations++;
        }
        if (g.cfs_on_enable) {
            *csts |= NVME_CSTS_CFS;
            return;
        }
        if (g.never_ready) {
            return;
        }
        g.sq[0] = (FQ){ true, asq, (uint16_t)((aqa & 0xFFFu) + 1u), 0, 0, 0, 0 };
        g.cq[0] = (FQ){ true, acq, (uint16_t)(((aqa >> 16) & 0xFFFu) + 1u), 0, 0, 1, 0 };
        *csts |= NVME_CSTS_RDY;
    } else if (!(v & NVME_CC_EN) && (old & NVME_CC_EN)) {
        g.disables++;
        if (!g.csts_stuck) {
            *csts &= ~(NVME_CSTS_RDY | NVME_CSTS_SHST);
        }
        memset(g.sq, 0, sizeof(g.sq));
        memset(g.cq, 0, sizeof(g.cq));
    }
    if (((v >> 14) & 3u) == 1u && (v & NVME_CC_EN)) {
        *csts = (*csts & ~NVME_CSTS_SHST) | NVME_CSTS_SHST_DONE;
    }
}

static uint64_t cap_value(uint32_t mqes0, uint32_t dstrd, bool nvm, uint32_t mpsmin) {
    return mqes0 | (1ULL << 16) | (20ULL << 24) | ((uint64_t)dstrd << 32) |
           ((uint64_t)(nvm ? 1u : 0u) << 37) | ((uint64_t)mpsmin << 48);
}

static void fake_reset(uint32_t mqes0, uint32_t dstrd) {
    uint8_t *arena = g.arena;
    memset(&g, 0, sizeof(g));
    g.arena = arena;
    memset(arena, 0xAB, ARENA_SZ);                     /* stale data: driver must clear queues */
    g.dstrd = dstrd;
    g.cap = cap_value(mqes0, dstrd, true, 0);
    g.lbads = 9;
    g.nn = 1;
    g.mdts = 5;                                         /* 128 KiB */
    for (uint32_t i = 0; i < sizeof(g.disk); i++) {
        g.disk[i] = (uint8_t)(i * 13u + (i >> 9));
    }
}

static NvmeCtrl make_ctrl(void) {
    NvmeCtrl c;
    memset(&c, 0, sizeof(c));
    c.regs = (NvmeRegs){ fake_rd, fake_wr, NULL };
    c.hhdm = (uint64_t)(uintptr_t)g.arena;
    for (unsigned i = 0; i < NVME_F_COUNT; i++) {
        c.frames[i] = 0x1000u * (i + 1u);
    }
    c.spin_limit = 1000;
    return c;
}

static void test_init(void) {
    fake_reset(255, 0);
    NvmeCtrl c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK && c.ready && !c.failed);
    CHECK(c.db_stride == 4 && c.admin.depth == NVME_QDEPTH && c.io.depth == NVME_QDEPTH);
    CHECK(g.regs[NVME_AQA / 4] == ((63u << 16) | 63u) && g.regs[NVME_ASQ / 4] == 0x1000 &&
          g.regs[NVME_ACQ / 4] == 0x2000 && g.regs[NVME_ASQ / 4 + 1] == 0);
    CHECK(c.nn == 1 && c.nsid == 1 && c.nsze == DISK_BLK && c.lba_size == 512);
    CHECK(c.max_xfer == 128u * 1024u && strcmp(c.model, "MAAT FAKE NVME") == 0);
    CHECK(g.sq[1].exists && g.cq[1].exists && g.sq[1].base == 0x3000 && g.cq[1].base == 0x4000);
    CHECK(g.violations == 0 && g.disables == 0);

    /* Firmware left it enabled: the driver disables before touching AQA/ASQ/ACQ. */
    NvmeCtrl again = make_ctrl();
    CHECK(nvme_init(&again) == STATUS_OK && g.disables == 1 && g.violations == 0);

    /* MDTS 0 means no limit: capped at one PRP list. */
    fake_reset(255, 0);
    g.mdts = 0;
    c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK && c.max_xfer == NVME_MAX_FRAMES * 4096u);

    /* Small controller: MQES 3 gives depth 4, stride 16 bytes. */
    fake_reset(3, 2);
    c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK && c.io.depth == 4 && c.db_stride == 16 && g.violations == 0);
}

static void test_init_errors(void) {
    NvmeCtrl c;
    fake_reset(255, 0);
    g.cap = cap_value(255, 0, false, 0);                /* no NVM command set */
    c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_ERR_HW_FAULT && !c.ready);
    g.cap = cap_value(255, 0, true, 1);                 /* minimum page 8 KiB */
    CHECK(nvme_init(&c) == STATUS_ERR_HW_FAULT);
    g.cap = cap_value(0, 0, true, 0);                   /* one-entry queues */
    CHECK(nvme_init(&c) == STATUS_ERR_HW_FAULT);

    fake_reset(255, 0);
    g.cfs_on_enable = true;
    c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_ERR_HW_FAULT);
    fake_reset(255, 0);
    g.never_ready = true;
    CHECK(nvme_init(&c) == STATUS_ERR_HW_TIMEOUT);
    fake_reset(255, 0);
    g.regs[NVME_CC / 4] = NVME_CC_EN;
    g.regs[NVME_CSTS / 4] = NVME_CSTS_RDY;
    g.csts_stuck = true;                                /* will not leave ready */
    CHECK(nvme_init(&c) == STATUS_ERR_HW_TIMEOUT);

    fake_reset(255, 0);
    g.nn = 0;
    CHECK(nvme_init(&c) == STATUS_ERR_HW_FAULT);
    fake_reset(255, 0);
    g.ms = 8;                                           /* metadata per block */
    CHECK(nvme_init(&c) == STATUS_ERR_ARG && !c.ready);
    fake_reset(255, 0);
    g.lbads = 13;                                       /* 8 KiB blocks */
    CHECK(nvme_init(&c) == STATUS_ERR_ARG);

    fake_reset(255, 0);
    c = make_ctrl();
    c.frames[NVME_F_PRPL] = 0x6800;
    CHECK(nvme_init(&c) == STATUS_ERR_ARG);
    c = make_ctrl();
    c.frames[NVME_F_IDENT] = 0;
    CHECK(nvme_init(&c) == STATUS_ERR_ARG);
    c = make_ctrl();
    c.spin_limit = 0;
    CHECK(nvme_init(&c) == STATUS_ERR_ARG);
    CHECK(nvme_init(NULL) == STATUS_ERR_ARG);
}

static void test_rw(void) {
    fake_reset(255, 0);
    NvmeCtrl c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK);
    const uint64_t base = 0x100000;

    /* One frame (PRP1 only), two frames (PRP2 direct), five frames (PRP list),
     * all scattered and out of order. */
    uint64_t f1[1] = { base + 0x9000 };
    CHECK(nvme_rw(&c, 3, 8, f1, 1, false) == STATUS_OK && g.last_prp_pages == 1);
    CHECK(memcmp(g.arena + f1[0], g.disk + 3 * 512, 4096) == 0);
    uint64_t f2[2] = { base + 0x20000, base + 0x5000 };
    CHECK(nvme_rw(&c, 40, 12, f2, 2, false) == STATUS_OK && g.last_prp_pages == 2 && g.last_nlb == 12);
    CHECK(memcmp(g.arena + f2[0], g.disk + 40 * 512, 4096) == 0 &&
          memcmp(g.arena + f2[1], g.disk + 48 * 512, 2048) == 0);
    uint64_t f5[6] = { base + 0x30000, base + 0x2000, base + 0x11000, base + 0x7000, base + 0x40000, 0 };
    CHECK(nvme_rw(&c, 100, 36, f5, 6, false) == STATUS_OK && g.last_prp_pages == 5);
    bool same = true;
    for (unsigned i = 0; i < 5; i++) {
        uint32_t len = i < 4 ? 4096u : 2048u;
        same = same && memcmp(g.arena + f5[i], g.disk + 100 * 512 + i * 4096u, len) == 0;
    }
    CHECK(same);
    CHECK(rd64m(c.frames[NVME_F_PRPL]) == f5[1] && rd64m(c.frames[NVME_F_PRPL] + 24) == f5[4]);

    /* Write and read back. */
    memset(g.arena + base + 0x50000, 0x5A, 4096);
    memset(g.arena + base + 0x51000, 0xA5, 4096);
    uint64_t wf[2] = { base + 0x50000, base + 0x51000 }, rf[2] = { base + 0x60000, base + 0x61000 };
    CHECK(nvme_rw(&c, 500, 16, wf, 2, true) == STATUS_OK);
    CHECK(g.disk[500 * 512] == 0x5A && g.disk[508 * 512] == 0xA5 && g.disk[516 * 512] != 0xA5);
    CHECK(nvme_rw(&c, 500, 16, rf, 2, false) == STATUS_OK &&
          memcmp(g.arena + rf[0], g.arena + wf[0], 8192) == 0);
    CHECK(nvme_flush(&c) == STATUS_OK);

    /* Largest transfer MDTS allows (128 KiB = 32 frames), and the last block. */
    uint64_t big[32];
    for (unsigned i = 0; i < 32; i++) {
        big[i] = base + 0x80000 + (31u - i) * 0x1000u;
    }
    CHECK(nvme_rw(&c, 1000, 256, big, 32, false) == STATUS_OK && g.last_prp_pages == 32);
    CHECK(memcmp(g.arena + big[31], g.disk + (1000 + 248) * 512, 4096) == 0);
    CHECK(nvme_rw(&c, DISK_BLK - 1, 1, f1, 1, false) == STATUS_OK);

    /* Refused before a doorbell is rung. */
    unsigned before = g.io_cmds;
    CHECK(nvme_rw(&c, DISK_BLK - 4, 8, f1, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(nvme_rw(&c, DISK_BLK, 1, f1, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(nvme_rw(&c, UINT64_MAX, 1, f1, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(nvme_rw(&c, 0, 0, f1, 1, false) == STATUS_ERR_ARG);
    CHECK(nvme_rw(&c, 0, 257, big, 32, false) == STATUS_ERR_ARG);        /* over MDTS */
    CHECK(nvme_rw(&c, 0, 9, f1, 1, false) == STATUS_ERR_ARG);            /* buffer too small */
    CHECK(nvme_rw(&c, 0, 1, NULL, 1, false) == STATUS_ERR_ARG);
    CHECK(nvme_rw(&c, 0, NVME_MAX_BLOCKS + 1u, big, 32, false) == STATUS_ERR_ARG);
    uint64_t bad[2] = { base, base + 0x1200 };
    CHECK(nvme_rw(&c, 0, 16, bad, 2, false) == STATUS_ERR_ARG);
    CHECK(g.io_cmds == before && g.violations == 0);
}

static void test_wrap_and_errors(void) {
    fake_reset(3, 1);                                   /* depth 4: phase flips every 4 commands */
    NvmeCtrl c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK && c.io.depth == 4);
    uint64_t f = 0x100000;
    bool ok = true;
    for (unsigned i = 0; i < 21; i++) {
        ok = ok && nvme_rw(&c, i * 8u, 8, &f, 1, false) == STATUS_OK &&
             memcmp(g.arena + f, g.disk + i * 8u * 512u, 4096) == 0;
    }
    CHECK(ok && c.io.phase == 0 && c.io.cq_head == 1);  /* 21 completions: 5 wraps, odd */
    CHECK(c.admin.phase == 0 && c.admin.cq_head == 0);  /* 4 admin commands on depth 4: one wrap */
    CHECK(g.violations == 0);

    /* Error status: reported, queues stay usable. */
    g.fail_status = 0x281;                              /* SCT 2, SC 0x81: unrecovered read */
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_ERR_HW_FAULT && c.last_status == 0x281 && !c.failed);
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_OK);
    g.fail_status = 0x4000 | 0x02;                      /* DNR + invalid field */
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_ERR_HW_FAULT && (c.last_status & 0x7FF) == 0x02);

    /* A completion for another command: the driver stops trusting the queue. */
    g.wrong_cid = true;
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_ERR_HW_FAULT && c.failed);
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_ERR_HW_FAULT);       /* refuses until re-init */
    CHECK(nvme_init(&c) == STATUS_OK && nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_OK);

    /* A command that never completes. */
    g.hang = true;
    CHECK(nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_ERR_HW_TIMEOUT && c.failed);
    g.hang = false;
    CHECK(nvme_init(&c) == STATUS_OK && nvme_rw(&c, 8, 8, &f, 1, false) == STATUS_OK);
}

static void test_4k_and_shutdown(void) {
    fake_reset(255, 0);
    g.lbads = 12;                                       /* 4096-byte blocks */
    NvmeCtrl c = make_ctrl();
    CHECK(nvme_init(&c) == STATUS_OK && c.lba_size == 4096 && c.nsze == DISK_BLK / 8);
    uint64_t f[2] = { 0x100000, 0x180000 };
    CHECK(nvme_rw(&c, 3, 2, f, 2, false) == STATUS_OK && g.last_nlb == 2 &&
          memcmp(g.arena + f[1], g.disk + 4 * 4096, 4096) == 0);
    CHECK(nvme_rw(&c, 0, 2, f, 1, false) == STATUS_ERR_ARG);
    CHECK(nvme_rw(&c, c.nsze - 1, 2, f, 2, false) == STATUS_ERR_OVERFLOW);

    CHECK(nvme_shutdown(&c) == STATUS_OK && !c.ready && g.deletes == 2);
    CHECK(!g.sq[1].exists && !(g.regs[NVME_CC / 4] & NVME_CC_EN) && !(g.regs[NVME_CSTS / 4] & NVME_CSTS_RDY));
    CHECK(((g.regs[NVME_CC / 4] >> 14) & 3u) == 1u);   /* SHN written before EN was cleared */
    CHECK(nvme_rw(&c, 0, 1, f, 1, false) == STATUS_ERR_ARG && nvme_flush(&c) == STATUS_ERR_ARG);
    CHECK(nvme_shutdown(NULL) == STATUS_ERR_ARG && g.violations == 0);
}

int main(void) {
    g.arena = aligned_alloc(4096, ARENA_SZ);
    if (!g.arena) {
        return 2;
    }
    uint8_t *arena = g.arena;
    test_init();
    test_init_errors();
    test_rw();
    test_wrap_and_errors();
    test_4k_and_shutdown();
    free(arena);
    printf("nvme_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail ? 1 : 0;
}
