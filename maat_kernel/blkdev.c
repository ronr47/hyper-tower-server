/* blkdev.c — see blkdev.h. */
#include "blkdev.h"

static StatusCode ahci_adapter(void *ctx, uint64_t lba, uint32_t count, const uint64_t *frames,
                               uint32_t nframes, bool write) {
    return ahci_rw((AhciPort *)ctx, lba, count, frames, nframes, write);
}

static StatusCode nvme_adapter(void *ctx, uint64_t lba, uint32_t count, const uint64_t *frames,
                               uint32_t nframes, bool write) {
    return nvme_rw((NvmeCtrl *)ctx, lba, count, frames, nframes, write);
}

StatusCode blk_from_ahci(BlkDev *d, AhciPort *p) {
    if (!d || !p || p->sectors == 0 || !p->started) {
        return STATUS_ERR_ARG;
    }
    *d = (BlkDev){ ahci_adapter, p, 512u, p->sectors, AHCI_MAX_PRDT };
    return STATUS_OK;
}

StatusCode blk_from_nvme(BlkDev *d, NvmeCtrl *c) {
    if (!d || !c || !c->ready || c->nsze == 0 || c->max_xfer < BLK_FRAME) {
        return STATUS_ERR_ARG;
    }
    uint32_t mf = c->max_xfer / BLK_FRAME;
    *d = (BlkDev){ nvme_adapter, c, c->lba_size, c->nsze, mf < NVME_MAX_FRAMES ? mf : NVME_MAX_FRAMES };
    return STATUS_OK;
}

static bool dev_ok(const BlkDev *d) {
    return d && d->rw && d->max_frames >= 1 && d->block_size >= 512u && d->block_size <= BLK_FRAME &&
           (d->block_size & (d->block_size - 1u)) == 0;
}

/* Frames a request of count blocks needs; 0 if it cannot be expressed. */
static uint64_t frames_for(const BlkDev *d, uint64_t count) {
    if (count > UINT64_MAX / d->block_size) {
        return 0;
    }
    uint64_t bytes = count * d->block_size;
    return bytes / BLK_FRAME + (bytes % BLK_FRAME != 0);
}

static StatusCode check_req(const BlkDev *d, uint64_t lba, uint64_t count, uint64_t nframes) {
    if (!dev_ok(d) || count == 0 || frames_for(d, count) != nframes) {
        return STATUS_ERR_ARG;
    }
    if (lba > d->nblocks || count > d->nblocks - lba) {
        return STATUS_ERR_OVERFLOW;
    }
    return STATUS_OK;
}

StatusCode blk_rw(const BlkDev *d, uint64_t lba, uint64_t count, const uint64_t *frames,
                  uint64_t nframes, bool write) {
    StatusCode rc = check_req(d, lba, count, nframes);
    if (rc != STATUS_OK || !frames) {
        return rc != STATUS_OK ? rc : STATUS_ERR_ARG;
    }
    const uint64_t per_frame = BLK_FRAME / d->block_size;           /* blocks per frame */
    const uint64_t per_cmd = (uint64_t)d->max_frames * per_frame;   /* blocks per command */
    for (uint64_t done = 0; done < count;) {
        uint64_t n = count - done < per_cmd ? count - done : per_cmd;
        uint64_t f0 = done / per_frame;
        uint64_t nf = frames_for(d, n);
        rc = d->rw(d->ctx, lba + done, (uint32_t)n, frames + f0, (uint32_t)nf, write);
        if (rc != STATUS_OK) {
            return rc;
        }
        done += n;
    }
    return STATUS_OK;
}

StatusCode blk_rw_contig(const BlkDev *d, uint64_t lba, uint64_t count, uint64_t pa, bool write) {
    uint64_t nframes = dev_ok(d) ? frames_for(d, count) : 0;
    StatusCode rc = check_req(d, lba, count, nframes);
    if (rc != STATUS_OK) {
        return rc;
    }
    if (pa == 0 || (pa & (BLK_FRAME - 1u)) != 0 || pa > UINT64_MAX - nframes * BLK_FRAME) {
        return STATUS_ERR_ARG;
    }
    /* Batches are a whole number of commands, so no command is cut short. */
    enum { LIST = 64 };
    uint64_t list[LIST];
    const uint64_t batch = d->max_frames >= LIST ? LIST : (LIST / d->max_frames) * d->max_frames;
    const uint64_t per_frame = BLK_FRAME / d->block_size;
    for (uint64_t f = 0; f < nframes; f += batch) {
        uint64_t nf = nframes - f < batch ? nframes - f : batch;
        for (uint64_t i = 0; i < nf; i++) {
            list[i] = pa + (f + i) * BLK_FRAME;
        }
        uint64_t first = f * per_frame;
        uint64_t n = count - first < nf * per_frame ? count - first : nf * per_frame;
        rc = blk_rw(d, lba + first, n, list, nf, write);
        if (rc != STATUS_OK) {
            return rc;
        }
    }
    return STATUS_OK;
}

static StatusCode part_from(BlkPart *out, const BlkDev *d, const DiscGptInfo *g, uint32_t i) {
    const DiscPartition *e = &g->parts[i];
    if (g->total_lbas != d->nblocks) {
        return STATUS_ERR_ARG;                      /* GPT read from a different disk */
    }
    if (e->first_lba > e->last_lba || e->first_lba < g->first_usable || e->last_lba > g->last_usable ||
        e->last_lba >= d->nblocks) {
        return STATUS_ERR_CORRUPT;
    }
    out->dev = d;
    out->first_lba = e->first_lba;
    out->nblocks = e->last_lba - e->first_lba + 1u;
    for (unsigned k = 0; k < 16; k++) {
        out->type_guid[k] = e->type_guid[k];
        out->unique_guid[k] = e->unique_guid[k];
    }
    return STATUS_OK;
}

StatusCode blk_part_open(BlkPart *out, const BlkDev *d, const DiscGptInfo *g, uint32_t index) {
    if (!out || !dev_ok(d) || !g || index >= g->recorded || index >= DISC_MAX_PARTITIONS) {
        return STATUS_ERR_ARG;
    }
    return part_from(out, d, g, index);
}

StatusCode blk_part_find_type(BlkPart *out, const BlkDev *d, const DiscGptInfo *g,
                              const uint8_t type[16]) {
    if (!out || !dev_ok(d) || !g || !type) {
        return STATUS_ERR_ARG;
    }
    for (uint32_t i = 0; i < g->recorded && i < DISC_MAX_PARTITIONS; i++) {
        bool eq = true;
        for (unsigned k = 0; k < 16; k++) {
            eq = eq && g->parts[i].type_guid[k] == type[k];
        }
        if (eq) {
            return part_from(out, d, g, i);
        }
    }
    return STATUS_ERR_ARG;
}

static StatusCode part_check(const BlkPart *p, uint64_t rel_lba, uint64_t count) {
    if (!p || !p->dev || count == 0) {
        return STATUS_ERR_ARG;
    }
    if (rel_lba > p->nblocks || count > p->nblocks - rel_lba) {
        return STATUS_ERR_OVERFLOW;
    }
    return STATUS_OK;
}

StatusCode blk_part_rw(const BlkPart *p, uint64_t rel_lba, uint64_t count, const uint64_t *frames,
                       uint64_t nframes, bool write) {
    StatusCode rc = part_check(p, rel_lba, count);
    return rc != STATUS_OK ? rc : blk_rw(p->dev, p->first_lba + rel_lba, count, frames, nframes, write);
}

StatusCode blk_part_rw_contig(const BlkPart *p, uint64_t rel_lba, uint64_t count, uint64_t pa,
                              bool write) {
    StatusCode rc = part_check(p, rel_lba, count);
    return rc != STATUS_OK ? rc : blk_rw_contig(p->dev, p->first_lba + rel_lba, count, pa, write);
}
