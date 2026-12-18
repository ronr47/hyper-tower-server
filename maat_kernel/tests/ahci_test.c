/* ahci_test.c — hosted tests for ahci.c against a fake HBA under ASan + UBSan.
 *
 * "Physical" memory is a host arena (hhdm = its address). The fake HBA
 * executes a command when slot 0 is written to PxCI: it reads the command
 * header and table the driver built in the arena, checks them, and moves
 * data between the arena and a fake disk through the PRDT. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../ahci.h"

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

#define ARENA_SZ   (1u << 20)
#define DISK_SECT  2048u                    /* 1 MiB disk */
#define PORT       2u

typedef struct {
    uint32_t regs[0x1100 / 4];
    uint8_t *arena;
    uint8_t disk[DISK_SECT * 512u];
    uint64_t disk_sectors;
    unsigned commands;          /* commands executed */
    unsigned violations;        /* protocol errors by the driver */
    bool fail_next;             /* next command ends with a task-file error */
    bool hang;                  /* commands never complete */
    bool short_xfer;            /* report one sector less in PRDBC */
    bool cr_stuck;              /* CR never clears */
    uint16_t id_w106;           /* IDENTIFY word 106 */
    uint32_t last_prdtl;
} FakeHba;

static FakeHba g_hba;

static uint32_t *reg(uint32_t off) {
    return &g_hba.regs[off / 4];
}
static uint32_t preg_off(uint32_t r) {
    return AHCI_PORT(PORT) + r;
}

static uint32_t rd32(const uint8_t *p) {
    uint32_t v;
    memcpy(&v, p, 4);
    return v;
}
static void wr32(uint8_t *p, uint32_t v) {
    memcpy(p, &v, 4);
}

static void execute(void) {
    uint32_t *pr = reg(AHCI_PORT(PORT));
    if (!(pr[AHCI_PxCMD / 4] & AHCI_CMD_ST) || !(pr[AHCI_PxCMD / 4] & AHCI_CMD_FRE)) {
        g_hba.violations++;
        return;
    }
    uint64_t clb = pr[AHCI_PxCLB / 4] | ((uint64_t)pr[AHCI_PxCLBU / 4] << 32);
    uint8_t *hdr = g_hba.arena + clb;
    uint32_t dw0 = rd32(hdr);
    uint32_t cfl = dw0 & 31u, w = (dw0 >> 6) & 1u, prdtl = dw0 >> 16;
    uint64_t ctba = rd32(hdr + 8) | ((uint64_t)rd32(hdr + 12) << 32);
    g_hba.last_prdtl = prdtl;
    if (cfl != 5 || (ctba & 127u) || ctba + 0x80u + prdtl * 16u > ARENA_SZ) {
        g_hba.violations++;
        return;
    }
    const uint8_t *fis = g_hba.arena + ctba;
    if (fis[0] != 0x27 || fis[1] != 0x80) {
        g_hba.violations++;
        return;
    }
    if (g_hba.hang) {
        return;                                    /* CI stays set */
    }
    g_hba.commands++;
    uint8_t cmd = fis[2];
    uint64_t lba = fis[4] | ((uint64_t)fis[5] << 8) | ((uint64_t)fis[6] << 16) |
                   ((uint64_t)fis[8] << 24) | ((uint64_t)fis[9] << 32) | ((uint64_t)fis[10] << 40);
    uint32_t count = fis[12] | ((uint32_t)fis[13] << 8);
    uint8_t id[512];
    uint8_t *src = NULL;
    uint32_t bytes = 0;
    bool to_disk = false;
    if (cmd == ATA_IDENTIFY) {
        memset(id, 0, sizeof(id));
        uint16_t words[256] = { 0 };
        words[83] = 1u << 10;
        words[100] = (uint16_t)g_hba.disk_sectors;
        words[101] = (uint16_t)(g_hba.disk_sectors >> 16);
        words[106] = g_hba.id_w106;
        memcpy(id, words, sizeof(id));
        src = id;
        bytes = 512;
        if (w) {
            g_hba.violations++;
        }
    } else if (cmd == ATA_READ_DMA_EXT || cmd == ATA_WRITE_DMA_EXT) {
        to_disk = cmd == ATA_WRITE_DMA_EXT;
        if (fis[7] != 0x40 || w != (to_disk ? 1u : 0u)) {
            g_hba.violations++;
        }
        if (count == 0 || lba + count > g_hba.disk_sectors) {
            g_hba.fail_next = true;                /* device aborts out-of-range access */
        } else {
            src = g_hba.disk + lba * 512u;
            bytes = count * 512u;
        }
    } else {
        g_hba.fail_next = true;
    }
    if (g_hba.fail_next) {
        g_hba.fail_next = false;
        pr[AHCI_PxTFD / 4] = 0x0451u;              /* ABRT in error, ERR|DRDY|DSC in status */
        pr[AHCI_PxIS / 4] |= 1u << 30;             /* TFES; CI stays set */
        return;
    }
    uint32_t done = 0;
    for (uint32_t i = 0; i < prdtl && done < bytes; i++) {
        const uint8_t *e = g_hba.arena + ctba + 0x80u + i * 16u;
        uint64_t dba = rd32(e) | ((uint64_t)rd32(e + 4) << 32);
        uint32_t len = (rd32(e + 12) & 0x3FFFFFu) + 1u;
        if (len > bytes - done) {
            len = bytes - done;
        }
        if (dba + len > ARENA_SZ) {
            g_hba.violations++;
            return;
        }
        if (to_disk) {
            memcpy(src + done, g_hba.arena + dba, len);
        } else {
            memcpy(g_hba.arena + dba, src + done, len);
        }
        done += len;
    }
    if (done != bytes) {
        g_hba.violations++;                        /* PRDT shorter than the command */
    }
    wr32(hdr + 4, g_hba.short_xfer ? done - 512u : done);
    pr[AHCI_PxTFD / 4] = 0x50u;
    pr[AHCI_PxIS / 4] |= 1u;                       /* DHRS */
    pr[AHCI_PxCI / 4] &= ~1u;
}

static uint32_t fake_rd(void *ctx, uint32_t off) {
    (void)ctx;
    return *reg(off);
}

static void fake_wr(void *ctx, uint32_t off, uint32_t v) {
    (void)ctx;
    uint32_t r = off >= AHCI_PORT(0) ? (off - AHCI_PORT(0)) % 0x80u : 0xFFFFu;
    if (off >= AHCI_PORT(0) && (r == AHCI_PxIS || r == AHCI_PxSERR)) {
        *reg(off) &= ~v;                           /* write-1-to-clear */
        return;
    }
    if (off >= AHCI_PORT(0) && r == AHCI_PxCMD) {
        uint32_t cmd = v & ~(AHCI_CMD_CR | AHCI_CMD_FR);
        if ((cmd & AHCI_CMD_ST) || g_hba.cr_stuck) {
            cmd |= AHCI_CMD_CR;
        }
        if (cmd & AHCI_CMD_FRE) {
            cmd |= AHCI_CMD_FR;
        }
        *reg(off) = cmd;
        if (!(cmd & AHCI_CMD_ST)) {
            *reg(off - AHCI_PxCMD + AHCI_PxCI) = 0;   /* clearing ST clears PxCI */
        }
        return;
    }
    if (off == preg_off(AHCI_PxCI)) {
        *reg(off) |= v;
        if (v & 1u) {
            execute();
        }
        return;
    }
    *reg(off) = v;
}

static void hba_reset(uint32_t cap) {
    uint8_t *arena = g_hba.arena;
    memset(&g_hba, 0, sizeof(g_hba));
    g_hba.arena = arena;
    memset(arena, 0, ARENA_SZ);
    g_hba.disk_sectors = DISK_SECT;
    for (uint32_t i = 0; i < DISK_SECT * 512u; i++) {
        g_hba.disk[i] = (uint8_t)(i * 7u + (i >> 9));
    }
    g_hba.id_w106 = 0x4000u;
    *reg(AHCI_CAP) = cap;
    *reg(AHCI_PI) = (1u << 1) | (1u << PORT);
    *reg(AHCI_PORT(1) + AHCI_PxSSTS) = 0x1u;               /* device, no phy */
    *reg(AHCI_PORT(1) + AHCI_PxSIG) = AHCI_SIG_ATA;
    *reg(AHCI_PORT(PORT) + AHCI_PxSSTS) = 0x113u;          /* DET=3, IPM=1, Gen1 */
    *reg(AHCI_PORT(PORT) + AHCI_PxSIG) = AHCI_SIG_ATA;
    /* firmware left the port running with stale errors */
    *reg(AHCI_PORT(PORT) + AHCI_PxCMD) = AHCI_CMD_ST | AHCI_CMD_CR | AHCI_CMD_FRE | AHCI_CMD_FR;
    *reg(AHCI_PORT(PORT) + AHCI_PxSERR) = 0xFFFF0000u;
    *reg(AHCI_PORT(PORT) + AHCI_PxIS) = 0x40000001u;
    *reg(AHCI_PORT(PORT) + AHCI_PxTFD) = 0x50u;
}

static AhciPort make_port(void) {
    AhciPort p;
    memset(&p, 0, sizeof(p));
    p.regs = (AhciRegs){ fake_rd, fake_wr, NULL };
    p.hhdm = (uint64_t)(uintptr_t)g_hba.arena;
    p.port = PORT;
    p.dma_pa = 0x1000;
    p.spin_limit = 1000;
    return p;
}

static void test_find_and_start(void) {
    hba_reset(0);
    AhciRegs r = { fake_rd, fake_wr, NULL };
    uint32_t port = 99;
    CHECK(ahci_find_port(&r, &port) == STATUS_OK && port == PORT);
    CHECK(*reg(AHCI_GHC) & AHCI_GHC_AE);
    *reg(AHCI_PORT(PORT) + AHCI_PxSIG) = 0xEB140101u;       /* ATAPI: not a disk */
    CHECK(ahci_find_port(&r, &port) == STATUS_ERR_HW_FAULT);
    CHECK(ahci_find_port(NULL, &port) == STATUS_ERR_ARG);

    hba_reset(0);
    AhciPort p = make_port();
    p.dma_pa = 0x1800;
    CHECK(ahci_port_start(&p) == STATUS_ERR_ARG);
    p.dma_pa = 0x100000000ULL;                               /* above 4 GiB without S64A */
    CHECK(ahci_port_start(&p) == STATUS_ERR_ARG);
    p.dma_pa = 0x1000;
    p.spin_limit = 0;
    CHECK(ahci_port_start(&p) == STATUS_ERR_ARG);
    p.spin_limit = 1000;
    memset(g_hba.arena + 0x1000, 0xEE, 4096);
    CHECK(ahci_port_start(&p) == STATUS_OK && p.started && !p.s64a);
    uint32_t *pr = reg(AHCI_PORT(PORT));
    CHECK(pr[AHCI_PxCLB / 4] == 0x1000 && pr[AHCI_PxCLBU / 4] == 0 &&
          pr[AHCI_PxFB / 4] == 0x1400 && pr[AHCI_PxFBU / 4] == 0);
    CHECK((pr[AHCI_PxCMD / 4] & (AHCI_CMD_ST | AHCI_CMD_FRE)) == (AHCI_CMD_ST | AHCI_CMD_FRE));
    CHECK(pr[AHCI_PxSERR / 4] == 0 && pr[AHCI_PxIS / 4] == 0 && pr[AHCI_PxIE / 4] == 0);
    CHECK(g_hba.arena[0x1000] == 0 && g_hba.arena[0x1FFF] == 0);   /* DMA area cleared */

    hba_reset(AHCI_CAP_S64A);
    p = make_port();
    CHECK(ahci_port_start(&p) == STATUS_OK && p.s64a);
    CHECK(ahci_port_stop(&p) == STATUS_OK && !p.started &&
          !(*reg(preg_off(AHCI_PxCMD)) & (AHCI_CMD_ST | AHCI_CMD_FRE | AHCI_CMD_CR | AHCI_CMD_FR)));

    hba_reset(0);
    g_hba.cr_stuck = true;
    p = make_port();
    CHECK(ahci_port_start(&p) == STATUS_ERR_HW_TIMEOUT && !p.started);
}

static void test_identify_and_rw(void) {
    hba_reset(0);
    AhciPort p = make_port();
    uint64_t f[4] = { 0x9000, 0x5000, 0x7000, 0x3000 };      /* deliberately out of order */
    CHECK(ahci_rw(&p, 0, 1, f, 1, false) == STATUS_ERR_ARG);     /* not started */
    CHECK(ahci_port_start(&p) == STATUS_OK);
    CHECK(ahci_rw(&p, 0, 1, f, 1, false) == STATUS_ERR_ARG);     /* size unknown before IDENTIFY */
    CHECK(ahci_identify(&p, 0x1800) == STATUS_ERR_ARG);
    CHECK(ahci_identify(&p, 0x2000) == STATUS_OK && p.sectors == DISK_SECT);
    CHECK(g_hba.violations == 0 && g_hba.commands == 1);

    /* 20 sectors at LBA 5 scattered over three non-adjacent frames. */
    CHECK(ahci_rw(&p, 5, 20, f, 4, false) == STATUS_OK && g_hba.last_prdtl == 3);
    CHECK(memcmp(g_hba.arena + 0x9000, g_hba.disk + 5 * 512, 4096) == 0 &&
          memcmp(g_hba.arena + 0x5000, g_hba.disk + 13 * 512, 4096) == 0 &&
          memcmp(g_hba.arena + 0x7000, g_hba.disk + 21 * 512, 2048) == 0);
    CHECK(g_hba.arena[0x7000 + 2048] == 0);                  /* nothing past the transfer */

    /* Write 8 sectors, read them back elsewhere. */
    memset(g_hba.arena + 0x3000, 0xC3, 4096);
    uint64_t wf = 0x3000, rf = 0xB000;
    CHECK(ahci_rw(&p, 100, 8, &wf, 1, true) == STATUS_OK);
    CHECK(g_hba.disk[100 * 512] == 0xC3 && g_hba.disk[108 * 512 - 1] == 0xC3 &&
          g_hba.disk[108 * 512] != 0xC3);
    CHECK(ahci_rw(&p, 100, 8, &rf, 1, false) == STATUS_OK &&
          memcmp(g_hba.arena + 0xB000, g_hba.arena + 0x3000, 4096) == 0);

    /* Last sector of the disk is reachable; one past it is not. */
    CHECK(ahci_rw(&p, DISK_SECT - 1, 1, &rf, 1, false) == STATUS_OK);
    unsigned before = g_hba.commands;
    CHECK(ahci_rw(&p, DISK_SECT - 4, 8, &rf, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(ahci_rw(&p, DISK_SECT, 1, &rf, 1, false) == STATUS_ERR_OVERFLOW);
    CHECK(ahci_rw(&p, UINT64_MAX, 1, &rf, 1, false) == STATUS_ERR_OVERFLOW);

    /* Argument checks never reach the device. */
    CHECK(ahci_rw(&p, 0, 0, f, 1, false) == STATUS_ERR_ARG);
    CHECK(ahci_rw(&p, 0, AHCI_MAX_COUNT + 1u, f, 1, false) == STATUS_ERR_ARG);
    CHECK(ahci_rw(&p, 0, 9, f, 1, false) == STATUS_ERR_ARG);        /* 4.5 KiB into one frame */
    CHECK(ahci_rw(&p, 0, 1, f, 0, false) == STATUS_ERR_ARG);
    CHECK(ahci_rw(&p, 0, 1, f, AHCI_MAX_PRDT + 1u, false) == STATUS_ERR_ARG);
    CHECK(ahci_rw(&p, 0, 1, NULL, 1, false) == STATUS_ERR_ARG);
    uint64_t bad[2] = { 0x3000, 0x4100 };
    CHECK(ahci_rw(&p, 0, 16, bad, 2, false) == STATUS_ERR_ARG);     /* unaligned second frame */
    uint64_t zero = 0, high = 0x100000000ULL;
    CHECK(ahci_rw(&p, 0, 1, &zero, 1, false) == STATUS_ERR_ARG);
    CHECK(ahci_rw(&p, 0, 1, &high, 1, false) == STATUS_ERR_ARG);    /* no S64A */
    CHECK(g_hba.commands == before && g_hba.violations == 0);
}

static void test_errors_and_recovery(void) {
    hba_reset(0);
    AhciPort p = make_port();
    uint64_t f = 0x3000;
    CHECK(ahci_port_start(&p) == STATUS_OK && ahci_identify(&p, 0x2000) == STATUS_OK);

    g_hba.fail_next = true;
    CHECK(ahci_rw(&p, 10, 1, &f, 1, false) == STATUS_ERR_HW_FAULT && (p.last_tfd & AHCI_TFD_ERR));
    CHECK(p.started && ahci_rw(&p, 10, 1, &f, 1, false) == STATUS_OK);     /* port recovered */
    CHECK(memcmp(g_hba.arena + 0x3000, g_hba.disk + 10 * 512, 512) == 0);

    g_hba.hang = true;
    CHECK(ahci_rw(&p, 11, 1, &f, 1, false) == STATUS_ERR_HW_TIMEOUT);
    g_hba.hang = false;
    CHECK(ahci_rw(&p, 11, 1, &f, 1, false) == STATUS_OK);

    g_hba.short_xfer = true;
    CHECK(ahci_rw(&p, 12, 2, &f, 1, false) == STATUS_ERR_HW_FAULT);
    g_hba.short_xfer = false;

    /* Device reports an unsupported logical sector size. */
    g_hba.id_w106 = 0x4000u | (1u << 12);
    CHECK(ahci_identify(&p, 0x2000) == STATUS_ERR_ARG);
    g_hba.id_w106 = 0x4000u;
    CHECK(ahci_identify(&p, 0x2000) == STATUS_OK && g_hba.violations == 0);
}

int main(void) {
    g_hba.arena = aligned_alloc(4096, ARENA_SZ);
    if (!g_hba.arena) {
        return 2;
    }
    test_find_and_start();
    test_identify_and_rw();
    test_errors_and_recovery();
    free(g_hba.arena);
    printf("ahci_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail ? 1 : 0;
}
