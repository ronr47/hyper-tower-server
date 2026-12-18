/* ahci.c — polled AHCI (SATA) driver. See ahci.h. */
#include "ahci.h"

static uint32_t prd(const AhciPort *p, uint32_t reg) {
    return p->regs.rd(p->regs.ctx, AHCI_PORT(p->port) + reg);
}
static void pwr(const AhciPort *p, uint32_t reg, uint32_t v) {
    p->regs.wr(p->regs.ctx, AHCI_PORT(p->port) + reg, v);
}

static volatile uint32_t *dma32(const AhciPort *p, uint32_t off) {
    return (volatile uint32_t *)(uintptr_t)(p->hhdm + p->dma_pa + off);
}
static volatile uint8_t *dma8(const AhciPort *p, uint32_t off) {
    return (volatile uint8_t *)(uintptr_t)(p->hhdm + p->dma_pa + off);
}

/* A frame the HBA may DMA to: nonzero, 4 KiB aligned, and below 4 GiB unless
 * the HBA supports 64-bit addressing. */
static bool frame_ok(const AhciPort *p, uint64_t pa) {
    if (pa == 0 || (pa & (AHCI_FRAME - 1u)) != 0 || pa > UINT64_MAX - AHCI_FRAME) {
        return false;
    }
    return p->s64a || pa + AHCI_FRAME <= (1ULL << 32);
}

/* Poll until (reg & mask) == want. */
static bool wait_reg(const AhciPort *p, uint32_t reg, uint32_t mask, uint32_t want) {
    for (uint32_t i = 0; i < p->spin_limit; i++) {
        if ((prd(p, reg) & mask) == want) {
            return true;
        }
        __asm__ volatile("pause");
    }
    return false;
}

StatusCode ahci_find_port(const AhciRegs *r, uint32_t *port_out) {
    if (!r || !r->rd || !r->wr || !port_out) {
        return STATUS_ERR_ARG;
    }
    uint32_t ghc = r->rd(r->ctx, AHCI_GHC);
    if (!(ghc & AHCI_GHC_AE)) {
        r->wr(r->ctx, AHCI_GHC, ghc | AHCI_GHC_AE);
    }
    uint32_t pi = r->rd(r->ctx, AHCI_PI);
    for (uint32_t port = 0; port < 32u; port++) {
        if (!(pi & (1u << port))) {
            continue;
        }
        uint32_t ssts = r->rd(r->ctx, AHCI_PORT(port) + AHCI_PxSSTS);
        if ((ssts & 0xFu) == 3u && ((ssts >> 8) & 0xFu) == 1u &&
            r->rd(r->ctx, AHCI_PORT(port) + AHCI_PxSIG) == AHCI_SIG_ATA) {
            *port_out = port;
            return STATUS_OK;
        }
    }
    return STATUS_ERR_HW_FAULT;
}

StatusCode ahci_port_stop(AhciPort *p) {
    if (!p || !p->regs.rd || !p->regs.wr || p->port >= 32u) {
        return STATUS_ERR_ARG;
    }
    uint32_t cmd = prd(p, AHCI_PxCMD);
    if (cmd & AHCI_CMD_ST) {
        pwr(p, AHCI_PxCMD, cmd & ~AHCI_CMD_ST);
    }
    if (!wait_reg(p, AHCI_PxCMD, AHCI_CMD_CR, 0)) {
        return STATUS_ERR_HW_TIMEOUT;
    }
    cmd = prd(p, AHCI_PxCMD);
    if (cmd & AHCI_CMD_FRE) {
        pwr(p, AHCI_PxCMD, cmd & ~AHCI_CMD_FRE);
    }
    if (!wait_reg(p, AHCI_PxCMD, AHCI_CMD_FR, 0)) {
        return STATUS_ERR_HW_TIMEOUT;
    }
    p->started = false;
    return STATUS_OK;
}

StatusCode ahci_port_start(AhciPort *p) {
    if (!p || !p->regs.rd || !p->regs.wr || p->port >= 32u || p->spin_limit == 0) {
        return STATUS_ERR_ARG;
    }
    p->s64a = (p->regs.rd(p->regs.ctx, AHCI_CAP) & AHCI_CAP_S64A) != 0;
    if (!frame_ok(p, p->dma_pa)) {
        return STATUS_ERR_ARG;
    }
    StatusCode rc = ahci_port_stop(p);
    if (rc != STATUS_OK) {
        return rc;
    }
    for (uint32_t off = 0; off < AHCI_FRAME; off += 4u) {
        *dma32(p, off) = 0;
    }
    uint64_t fb = p->dma_pa + AHCI_FIS_OFF;
    pwr(p, AHCI_PxCLB, (uint32_t)p->dma_pa);
    pwr(p, AHCI_PxCLBU, (uint32_t)(p->dma_pa >> 32));
    pwr(p, AHCI_PxFB, (uint32_t)fb);
    pwr(p, AHCI_PxFBU, (uint32_t)(fb >> 32));
    pwr(p, AHCI_PxIE, 0);
    pwr(p, AHCI_PxSERR, 0xFFFFFFFFu);      /* write-1-to-clear */
    pwr(p, AHCI_PxIS, 0xFFFFFFFFu);
    pwr(p, AHCI_PxCMD, prd(p, AHCI_PxCMD) | AHCI_CMD_FRE);
    if (!wait_reg(p, AHCI_PxTFD, AHCI_TFD_BSY | AHCI_TFD_DRQ, 0)) {
        return STATUS_ERR_HW_TIMEOUT;
    }
    pwr(p, AHCI_PxCMD, prd(p, AHCI_PxCMD) | AHCI_CMD_ST);
    p->started = true;
    return STATUS_OK;
}

/* After a task-file error or a hung command: stop the command engine, clear
 * the error state and start it again (AHCI 1.3.1, section 6.2.2.1). */
static void recover(AhciPort *p) {
    pwr(p, AHCI_PxCMD, prd(p, AHCI_PxCMD) & ~AHCI_CMD_ST);
    (void)wait_reg(p, AHCI_PxCMD, AHCI_CMD_CR, 0);
    pwr(p, AHCI_PxSERR, 0xFFFFFFFFu);
    pwr(p, AHCI_PxIS, 0xFFFFFFFFu);
    if (wait_reg(p, AHCI_PxTFD, AHCI_TFD_BSY | AHCI_TFD_DRQ, 0)) {
        pwr(p, AHCI_PxCMD, prd(p, AHCI_PxCMD) | AHCI_CMD_ST);
    } else {
        p->started = false;     /* device still busy: caller must restart the port */
    }
}

static StatusCode issue(AhciPort *p, uint8_t ata_cmd, uint64_t lba, uint32_t count,
                        const uint64_t *frames, uint32_t nentries, uint32_t bytes, bool write) {
    if (!wait_reg(p, AHCI_PxTFD, AHCI_TFD_BSY | AHCI_TFD_DRQ, 0)) {
        p->last_tfd = prd(p, AHCI_PxTFD);
        recover(p);
        return STATUS_ERR_HW_TIMEOUT;
    }
    /* Command table: H2D register FIS, then one PRDT entry per frame. */
    for (uint32_t off = 0; off < 0x80u; off += 4u) {
        *dma32(p, AHCI_CT_OFF + off) = 0;
    }
    volatile uint8_t *fis = dma8(p, AHCI_CT_OFF);
    fis[0] = 0x27u;                          /* FIS type: register, host to device */
    fis[1] = 0x80u;                          /* C: this is a command */
    fis[2] = ata_cmd;
    fis[4] = (uint8_t)lba;
    fis[5] = (uint8_t)(lba >> 8);
    fis[6] = (uint8_t)(lba >> 16);
    fis[7] = ata_cmd == ATA_IDENTIFY ? 0u : 0x40u;   /* device: LBA mode */
    fis[8] = (uint8_t)(lba >> 24);
    fis[9] = (uint8_t)(lba >> 32);
    fis[10] = (uint8_t)(lba >> 40);
    fis[12] = (uint8_t)count;
    fis[13] = (uint8_t)(count >> 8);
    uint32_t rem = bytes;
    for (uint32_t i = 0; i < nentries; i++) {
        uint32_t len = rem < AHCI_FRAME ? rem : AHCI_FRAME;
        uint32_t e = AHCI_CT_OFF + 0x80u + i * 16u;
        *dma32(p, e) = (uint32_t)frames[i];
        *dma32(p, e + 4) = (uint32_t)(frames[i] >> 32);
        *dma32(p, e + 8) = 0;
        *dma32(p, e + 12) = len - 1u;        /* byte count, 0-based; no interrupt */
        rem -= len;
    }
    /* Command header, slot 0: CFL = 5 dwords, W, PRDTL. */
    uint64_t ctba = p->dma_pa + AHCI_CT_OFF;
    *dma32(p, AHCI_CL_OFF + 0) = 5u | (write ? (1u << 6) : 0u) | (nentries << 16);
    *dma32(p, AHCI_CL_OFF + 4) = 0;          /* PRDBC, written by the HBA */
    *dma32(p, AHCI_CL_OFF + 8) = (uint32_t)ctba;
    *dma32(p, AHCI_CL_OFF + 12) = (uint32_t)(ctba >> 32);
    for (uint32_t off = 16; off < 32u; off += 4u) {
        *dma32(p, AHCI_CL_OFF + off) = 0;
    }
    __atomic_thread_fence(__ATOMIC_SEQ_CST);   /* tables visible before the doorbell */

    pwr(p, AHCI_PxIS, 0xFFFFFFFFu);
    pwr(p, AHCI_PxCI, 1u);
    for (uint32_t i = 0;; i++) {
        uint32_t is = prd(p, AHCI_PxIS);
        if (is & AHCI_IS_ERRORS) {
            p->last_tfd = prd(p, AHCI_PxTFD);
            recover(p);
            return STATUS_ERR_HW_FAULT;
        }
        if (!(prd(p, AHCI_PxCI) & 1u)) {
            break;
        }
        if (i >= p->spin_limit) {
            p->last_tfd = prd(p, AHCI_PxTFD);
            recover(p);
            return STATUS_ERR_HW_TIMEOUT;
        }
        __asm__ volatile("pause");
    }
    __atomic_thread_fence(__ATOMIC_SEQ_CST);
    uint32_t tfd = prd(p, AHCI_PxTFD);
    if ((tfd & AHCI_TFD_ERR) || *dma32(p, AHCI_CL_OFF + 4) != bytes) {
        p->last_tfd = tfd;
        return STATUS_ERR_HW_FAULT;
    }
    return STATUS_OK;
}

static uint16_t idw(const volatile uint8_t *id, uint32_t word) {
    return (uint16_t)(id[word * 2u] | (id[word * 2u + 1u] << 8));
}

StatusCode ahci_identify(AhciPort *p, uint64_t buf_pa) {
    if (!p || !p->started || !frame_ok(p, buf_pa)) {
        return STATUS_ERR_ARG;
    }
    StatusCode rc = issue(p, ATA_IDENTIFY, 0, 0, &buf_pa, 1, AHCI_SECTOR, false);
    if (rc != STATUS_OK) {
        return rc;
    }
    const volatile uint8_t *id = (const volatile uint8_t *)(uintptr_t)(p->hhdm + buf_pa);
    uint16_t w106 = idw(id, 106);
    if ((w106 & 0xC000u) == 0x4000u && (w106 & (1u << 12))) {
        return STATUS_ERR_ARG;               /* logical sector larger than 512 bytes */
    }
    uint64_t sectors;
    if (idw(id, 83) & (1u << 10)) {          /* LBA48 feature set */
        sectors = (uint64_t)idw(id, 100) | ((uint64_t)idw(id, 101) << 16) |
                  ((uint64_t)idw(id, 102) << 32) | ((uint64_t)idw(id, 103) << 48);
    } else {
        sectors = (uint64_t)idw(id, 60) | ((uint64_t)idw(id, 61) << 16);
    }
    if (sectors == 0 || sectors > (1ULL << 48)) {
        return STATUS_ERR_HW_FAULT;
    }
    p->sectors = sectors;
    return STATUS_OK;
}

StatusCode ahci_rw(AhciPort *p, uint64_t lba, uint32_t count, const uint64_t *frames,
                   uint32_t nframes, bool write) {
    if (!p || !p->started || p->sectors == 0 || !frames || count == 0 || count > AHCI_MAX_COUNT ||
        nframes == 0 || nframes > AHCI_MAX_PRDT) {
        return STATUS_ERR_ARG;
    }
    uint32_t bytes = count * AHCI_SECTOR;
    uint32_t nentries = (bytes + AHCI_FRAME - 1u) / AHCI_FRAME;
    if (nentries > nframes) {
        return STATUS_ERR_ARG;               /* buffer smaller than the transfer */
    }
    for (uint32_t i = 0; i < nentries; i++) {
        if (!frame_ok(p, frames[i])) {
            return STATUS_ERR_ARG;
        }
    }
    if (lba > p->sectors || count > p->sectors - lba) {
        return STATUS_ERR_OVERFLOW;
    }
    return issue(p, write ? ATA_WRITE_DMA_EXT : ATA_READ_DMA_EXT, lba, count, frames, nentries,
                 bytes, write);
}
