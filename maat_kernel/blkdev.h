/* blkdev.h — one block-device interface over AHCI and NVMe, plus GPT
 * partitions as bounds-checked windows onto a device.
 *
 * Buffers are lists of 4 KiB physical frames, as in the drivers. A request
 * of `count` blocks must need exactly `nframes` frames (the last may be
 * partly used); blk_rw splits it into commands no larger than the device's
 * per-command frame limit. blk_rw_contig does the same for a physically
 * contiguous buffer without needing a frame array from the caller. */
#ifndef MAAT_BLKDEV_H
#define MAAT_BLKDEV_H

#include <stdbool.h>
#include <stdint.h>

#include "ahci.h"
#include "discovery.h"
#include "nvme.h"
#include "storage_and_elf.h"

#define BLK_FRAME 4096u

/* One command: count blocks at lba, frames in order. The device has already
 * been bounds-checked by blk_rw; the callback may check again. */
typedef StatusCode (*BlkRwFn)(void *ctx, uint64_t lba, uint32_t count, const uint64_t *frames,
                              uint32_t nframes, bool write);

typedef struct {
    BlkRwFn rw;
    void *ctx;
    uint32_t block_size;      /* power of two, 512..4096 */
    uint64_t nblocks;
    uint32_t max_frames;      /* frames per command, >= 1 */
} BlkDev;

typedef struct {
    const BlkDev *dev;
    uint64_t first_lba;       /* absolute LBA on dev */
    uint64_t nblocks;
    uint8_t type_guid[16];
    uint8_t unique_guid[16];
} BlkPart;

/* STATUS_ERR_ARG if the port has no IDENTIFY data yet. */
StatusCode blk_from_ahci(BlkDev *d, AhciPort *p);
/* STATUS_ERR_ARG if the controller is not ready. max_frames honours MDTS. */
StatusCode blk_from_nvme(BlkDev *d, NvmeCtrl *c);

/* STATUS_ERR_ARG: bad device, count 0, or nframes not exactly the frames the
 * request needs. STATUS_ERR_OVERFLOW: [lba, lba+count) passes the end.
 * Otherwise the first driver error; earlier chunks may have completed. */
StatusCode blk_rw(const BlkDev *d, uint64_t lba, uint64_t count, const uint64_t *frames,
                  uint64_t nframes, bool write);
/* Same, for a 4 KiB-aligned physically contiguous buffer at pa. */
StatusCode blk_rw_contig(const BlkDev *d, uint64_t lba, uint64_t count, uint64_t pa, bool write);

/* Partition `index` of parts[] (used entries in table order). The GPT must
 * describe this device: total_lbas == nblocks, and the partition must lie in
 * the usable range. STATUS_ERR_ARG / STATUS_ERR_CORRUPT otherwise. */
StatusCode blk_part_open(BlkPart *out, const BlkDev *d, const DiscGptInfo *g, uint32_t index);
/* First partition whose type GUID equals `type` (on-disk byte order). */
StatusCode blk_part_find_type(BlkPart *out, const BlkDev *d, const DiscGptInfo *g,
                              const uint8_t type[16]);

/* LBAs are relative to the partition; never touches blocks outside it. */
StatusCode blk_part_rw(const BlkPart *p, uint64_t rel_lba, uint64_t count, const uint64_t *frames,
                       uint64_t nframes, bool write);
StatusCode blk_part_rw_contig(const BlkPart *p, uint64_t rel_lba, uint64_t count, uint64_t pa,
                              bool write);

#endif /* MAAT_BLKDEV_H */
