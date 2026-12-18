/* nvme.c — polled NVMe driver. See nvme.h. */
#include "nvme.h"

static uint32_t rd(const NvmeCtrl *c, uint32_t off) {
    return c->regs.rd(c->regs.ctx, off);
}
static void wr(const NvmeCtrl *c, uint32_t off, uint32_t v) {
    c->regs.wr(c->regs.ctx, off, v);
}
static void wr64(const NvmeCtrl *c, uint32_t off, uint64_t v) {
    wr(c, off, (uint32_t)v);            /* controller is disabled: two halves are fine */
    wr(c, off + 4u, (uint32_t)(v >> 32));
}

static volatile uint32_t *mem32(const NvmeCtrl *c, uint64_t pa) {
    return (volatile uint32_t *)(uintptr_t)(c->hhdm + pa);
}
static volatile uint8_t *mem8(const NvmeCtrl *c, uint64_t pa) {
    return (volatile uint8_t *)(uintptr_t)(c->hhdm + pa);
}

static bool frame_ok(uint64_t pa) {
    return pa != 0 && (pa & (NVME_FRAME - 1u)) == 0 && pa <= UINT64_MAX - NVME_FRAME;
}

static bool wait_csts(const NvmeCtrl *c, uint32_t mask, uint32_t want, bool stop_on_cfs) {
    for (uint32_t i = 0; i < c->spin_limit; i++) {
        uint32_t s = rd(c, NVME_CSTS);
        if (stop_on_cfs && (s & NVME_CSTS_CFS)) {
            return false;
        }
        if ((s & mask) == want) {
            return true;
        }
        __asm__ volatile("pause");
    }
    return false;
}

static uint32_t sq_doorbell(const NvmeCtrl *c, uint16_t qid) {
    return NVME_DOORBELL + (2u * qid) * c->db_stride;
}
static uint32_t cq_doorbell(const NvmeCtrl *c, uint16_t qid) {
    return NVME_DOORBELL + (2u * qid + 1u) * c->db_stride;
}

/* Submit cmd[16] (dword 0 opcode only; the CID is filled in) and wait for its
 * completion. dw0_out receives completion dword 0. */
static StatusCode submit(NvmeCtrl *c, NvmeQueue *q, uint32_t cmd[16], uint32_t *dw0_out) {
    if (c->failed) {
        return STATUS_ERR_HW_FAULT;
    }
    uint16_t cid = q->next_cid++;
    if (q->next_cid == 0) {
        q->next_cid = 1;
    }
    cmd[0] = (cmd[0] & 0xFFu) | ((uint32_t)cid << 16);
    uint64_t slot = q->sq_pa + (uint64_t)q->sq_tail * 64u;
    for (uint32_t i = 0; i < 16; i++) {
        *mem32(c, slot + i * 4u) = cmd[i];
    }
    q->sq_tail = (uint16_t)((q->sq_tail + 1u) % q->depth);
    __atomic_thread_fence(__ATOMIC_SEQ_CST);      /* SQE visible before the doorbell */
    wr(c, sq_doorbell(c, q->qid), q->sq_tail);

    uint64_t cqe = q->cq_pa + (uint64_t)q->cq_head * 16u;
    for (uint32_t i = 0;; i++) {
        uint32_t dw3 = *mem32(c, cqe + 12u);
        if (((dw3 >> 16) & 1u) == q->phase) {
            __atomic_thread_fence(__ATOMIC_SEQ_CST);
            uint32_t dw2 = *mem32(c, cqe + 8u);
            uint32_t dw0 = *mem32(c, cqe);
            q->cq_head = (uint16_t)((q->cq_head + 1u) % q->depth);
            if (q->cq_head == 0) {
                q->phase ^= 1u;
            }
            wr(c, cq_doorbell(c, q->qid), q->cq_head);
            if ((dw3 & 0xFFFFu) != cid || (dw2 >> 16) != q->qid) {
                c->failed = true;                 /* not our completion: state unknown */
                return STATUS_ERR_HW_FAULT;
            }
            uint16_t status = (uint16_t)(dw3 >> 17);   /* SC 7:0, SCT 10:8, CRD, M, DNR */
            if (status & 0x7FFu) {
                c->last_status = status;
                return STATUS_ERR_HW_FAULT;
            }
            if (dw0_out) {
                *dw0_out = dw0;
            }
            return STATUS_OK;
        }
        if (i >= c->spin_limit) {
            c->failed = true;
            return STATUS_ERR_HW_TIMEOUT;
        }
        __asm__ volatile("pause");
    }
}

static void cmd_clear(uint32_t cmd[16]) {
    for (uint32_t i = 0; i < 16; i++) {
        cmd[i] = 0;
    }
}

static StatusCode admin(NvmeCtrl *c, uint8_t opc, uint32_t nsid, uint64_t prp1, uint32_t cdw10,
                        uint32_t cdw11) {
    uint32_t cmd[16];
    cmd_clear(cmd);
    cmd[0] = opc;
    cmd[1] = nsid;
    cmd[6] = (uint32_t)prp1;
    cmd[7] = (uint32_t)(prp1 >> 32);
    cmd[10] = cdw10;
    cmd[11] = cdw11;
    return submit(c, &c->admin, cmd, NULL);
}

static uint32_t id32(const volatile uint8_t *b, uint32_t off) {
    return (uint32_t)b[off] | ((uint32_t)b[off + 1] << 8) | ((uint32_t)b[off + 2] << 16) |
           ((uint32_t)b[off + 3] << 24);
}

static void zero_frame(const NvmeCtrl *c, uint64_t pa) {
    for (uint32_t off = 0; off < NVME_FRAME; off += 4u) {
        *mem32(c, pa + off) = 0;
    }
}

static StatusCode disable(NvmeCtrl *c) {
    uint32_t cc = rd(c, NVME_CC);
    if ((cc & NVME_CC_EN) || (rd(c, NVME_CSTS) & NVME_CSTS_RDY)) {
        wr(c, NVME_CC, cc & ~NVME_CC_EN);
        if (!wait_csts(c, NVME_CSTS_RDY, 0, false)) {
            return STATUS_ERR_HW_TIMEOUT;
        }
    }
    return STATUS_OK;
}

StatusCode nvme_init(NvmeCtrl *c) {
    if (!c || !c->regs.rd || !c->regs.wr || c->spin_limit == 0) {
        return STATUS_ERR_ARG;
    }
    for (unsigned i = 0; i < NVME_F_COUNT; i++) {
        if (!frame_ok(c->frames[i])) {
            return STATUS_ERR_ARG;
        }
    }
    c->ready = false;
    c->failed = false;
    c->last_status = 0;
    uint64_t cap = (uint64_t)rd(c, NVME_CAP) | ((uint64_t)rd(c, NVME_CAP + 4u) << 32);
    uint32_t mqes = (uint32_t)(cap & 0xFFFFu) + 1u;          /* 0-based in CAP */
    uint32_t dstrd = (uint32_t)(cap >> 32) & 0xFu;
    bool nvm_css = (cap >> 37) & 1u;
    uint32_t mpsmin = (uint32_t)(cap >> 48) & 0xFu;
    if (!nvm_css || mpsmin != 0 || mqes < 2u) {
        return STATUS_ERR_HW_FAULT;                           /* cannot drive this controller */
    }
    c->db_stride = 4u << dstrd;
    uint16_t depth = (uint16_t)(mqes < NVME_QDEPTH ? mqes : NVME_QDEPTH);

    StatusCode rc = disable(c);
    if (rc != STATUS_OK) {
        return rc;
    }
    for (unsigned i = 0; i < NVME_F_COUNT; i++) {
        zero_frame(c, c->frames[i]);
    }
    c->admin = (NvmeQueue){ c->frames[NVME_F_ASQ], c->frames[NVME_F_ACQ], 0, depth, 0, 0, 1, 1 };
    c->io = (NvmeQueue){ c->frames[NVME_F_IOSQ], c->frames[NVME_F_IOCQ], 1, depth, 0, 0, 1, 1 };
    wr(c, NVME_AQA, ((uint32_t)(depth - 1u) << 16) | (depth - 1u));
    wr64(c, NVME_ASQ, c->admin.sq_pa);
    wr64(c, NVME_ACQ, c->admin.cq_pa);
    wr(c, NVME_CC, NVME_CC_EN | NVME_CC_IOSQES | NVME_CC_IOCQES);   /* NVM set, 4 KiB pages */
    if (!wait_csts(c, NVME_CSTS_RDY, NVME_CSTS_RDY, true)) {
        return (rd(c, NVME_CSTS) & NVME_CSTS_CFS) ? STATUS_ERR_HW_FAULT : STATUS_ERR_HW_TIMEOUT;
    }

    /* IDENTIFY controller: model, MDTS, namespace count. */
    uint64_t id = c->frames[NVME_F_IDENT];
    rc = admin(c, NVME_ADM_IDENTIFY, 0, id, 1u, 0);
    if (rc != STATUS_OK) {
        return rc;
    }
    const volatile uint8_t *b = mem8(c, id);
    for (uint32_t i = 0; i < 40; i++) {
        uint8_t ch = b[24 + i];
        c->model[i] = (char)(ch >= 0x20 && ch < 0x7F ? ch : '?');
    }
    c->model[40] = 0;
    for (int i = 39; i >= 0 && c->model[i] == ' '; i--) {
        c->model[i] = 0;
    }
    uint32_t mdts = b[77];
    uint64_t cap_bytes = (uint64_t)NVME_MAX_FRAMES * NVME_FRAME;
    uint64_t mdts_bytes = mdts == 0 || mdts > 20u ? cap_bytes : (uint64_t)NVME_FRAME << mdts;
    c->max_xfer = (uint32_t)(mdts_bytes < cap_bytes ? mdts_bytes : cap_bytes);
    c->nn = id32(b, 516);
    if (c->nn == 0) {
        return STATUS_ERR_HW_FAULT;
    }

    /* IDENTIFY namespace 1: size and the formatted LBA format. */
    zero_frame(c, id);
    rc = admin(c, NVME_ADM_IDENTIFY, 1, id, 0, 0);
    if (rc != STATUS_OK) {
        return rc;
    }
    c->nsid = 1;
    c->nsze = (uint64_t)id32(b, 0) | ((uint64_t)id32(b, 4) << 32);
    uint32_t fmt = b[26] & 0xFu;
    uint32_t lbaf = id32(b, 128 + 4 * fmt);
    uint32_t ms = lbaf & 0xFFFFu, lbads = (lbaf >> 16) & 0xFFu;
    if (c->nsze == 0) {
        return STATUS_ERR_HW_FAULT;
    }
    if (ms != 0 || lbads < 9u || lbads > 12u) {
        return STATUS_ERR_ARG;                                /* metadata or unsupported block size */
    }
    c->lba_size = 1u << lbads;

    /* I/O queue pair 1, physically contiguous, polled (no interrupts). */
    uint32_t qsize = ((uint32_t)(depth - 1u) << 16) | 1u;
    rc = admin(c, NVME_ADM_CREATE_CQ, 0, c->io.cq_pa, qsize, 1u);
    if (rc == STATUS_OK) {
        rc = admin(c, NVME_ADM_CREATE_SQ, 0, c->io.sq_pa, qsize, (1u << 16) | 1u);
    }
    if (rc != STATUS_OK) {
        return rc;
    }
    c->ready = true;
    return STATUS_OK;
}

StatusCode nvme_rw(NvmeCtrl *c, uint64_t lba, uint32_t count, const uint64_t *frames,
                   uint32_t nframes, bool write) {
    if (!c || !c->ready || !frames || count == 0 || count > NVME_MAX_BLOCKS || nframes == 0) {
        return STATUS_ERR_ARG;
    }
    if (c->failed) {
        return STATUS_ERR_HW_FAULT;
    }
    uint64_t bytes = (uint64_t)count * c->lba_size;
    uint64_t nentries = (bytes + NVME_FRAME - 1u) / NVME_FRAME;
    if (bytes > c->max_xfer || nentries > nframes || nentries > NVME_MAX_FRAMES) {
        return STATUS_ERR_ARG;
    }
    for (uint64_t i = 0; i < nentries; i++) {
        if (!frame_ok(frames[i])) {
            return STATUS_ERR_ARG;
        }
    }
    if (lba > c->nsze || count > c->nsze - lba) {
        return STATUS_ERR_OVERFLOW;
    }
    uint64_t prp2 = 0;
    if (nentries == 2) {
        prp2 = frames[1];
    } else if (nentries > 2) {
        uint64_t list = c->frames[NVME_F_PRPL];
        for (uint64_t i = 1; i < nentries; i++) {
            *mem32(c, list + (i - 1u) * 8u) = (uint32_t)frames[i];
            *mem32(c, list + (i - 1u) * 8u + 4u) = (uint32_t)(frames[i] >> 32);
        }
        prp2 = list;
    }
    uint32_t cmd[16];
    cmd_clear(cmd);
    cmd[0] = write ? NVME_IO_WRITE : NVME_IO_READ;
    cmd[1] = c->nsid;
    cmd[6] = (uint32_t)frames[0];
    cmd[7] = (uint32_t)(frames[0] >> 32);
    cmd[8] = (uint32_t)prp2;
    cmd[9] = (uint32_t)(prp2 >> 32);
    cmd[10] = (uint32_t)lba;
    cmd[11] = (uint32_t)(lba >> 32);
    cmd[12] = count - 1u;                                     /* NLB, 0-based */
    return submit(c, &c->io, cmd, NULL);
}

StatusCode nvme_flush(NvmeCtrl *c) {
    if (!c || !c->ready) {
        return STATUS_ERR_ARG;
    }
    uint32_t cmd[16];
    cmd_clear(cmd);
    cmd[0] = NVME_IO_FLUSH;
    cmd[1] = c->nsid;
    return submit(c, &c->io, cmd, NULL);
}

StatusCode nvme_shutdown(NvmeCtrl *c) {
    if (!c || !c->regs.rd || !c->regs.wr) {
        return STATUS_ERR_ARG;
    }
    StatusCode rc = STATUS_OK;
    if (c->ready && !c->failed) {
        rc = admin(c, NVME_ADM_DELETE_SQ, 0, 0, 1u, 0);
        StatusCode rc2 = admin(c, NVME_ADM_DELETE_CQ, 0, 0, 1u, 0);
        rc = rc != STATUS_OK ? rc : rc2;
    }
    c->ready = false;
    uint32_t cc = rd(c, NVME_CC);
    if (cc & NVME_CC_EN) {
        wr(c, NVME_CC, (cc & ~(3u << 14)) | NVME_CC_SHN_NORMAL);
        if (!wait_csts(c, NVME_CSTS_SHST, NVME_CSTS_SHST_DONE, false) && rc == STATUS_OK) {
            rc = STATUS_ERR_HW_TIMEOUT;
        }
    }
    StatusCode rc3 = disable(c);
    return rc != STATUS_OK ? rc : rc3;
}
