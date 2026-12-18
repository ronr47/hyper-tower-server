/* nvme.h — polled NVMe driver: controller reset and enable, admin queue,
 * IDENTIFY controller/namespace 1, one I/O queue pair, PRP read/write/flush,
 * normal shutdown.
 *
 * Registers are reached through caller-supplied accessors (UC MMIO in the
 * kernel, a fake controller in host tests). Data buffers are lists of 4 KiB
 * frames: PRP1 = frame 0, PRP2 = frame 1 or a PRP list of frames 1..n-1, so a
 * transfer never needs physically contiguous memory.
 *
 * Every completion is matched by phase tag, command identifier and
 * submission queue id. A completion with the wrong identity, or a command
 * that never completes, leaves the queues in an unknown state: the
 * controller is marked failed and must be re-initialised. A command that
 * completes with an error status is reported and the queues stay usable.
 *
 * Single CPU, one command in flight, no interrupts; timeouts are counted in
 * register/memory polls (spin_limit), not wall time.
 */
#ifndef MAAT_NVME_H
#define MAAT_NVME_H

#include "storage_and_elf.h"

#define NVME_FRAME        4096u
#define NVME_QDEPTH       64u        /* 64 x 64 B SQEs = one frame */
#define NVME_MAX_FRAMES   64u        /* per command: 256 KiB, one PRP list page */
#define NVME_MAX_BLOCKS   65536u     /* NLB is 16-bit, 0-based */

/* Controller registers */
#define NVME_CAP          0x00u
#define NVME_CC           0x14u
#define NVME_CSTS         0x1Cu
#define NVME_AQA          0x24u
#define NVME_ASQ          0x28u
#define NVME_ACQ          0x30u
#define NVME_DOORBELL     0x1000u

#define NVME_CC_EN        (1u << 0)
#define NVME_CC_SHN_NORMAL (1u << 14)
#define NVME_CC_IOSQES    (6u << 16)  /* 64-byte SQE */
#define NVME_CC_IOCQES    (4u << 20)  /* 16-byte CQE */
#define NVME_CSTS_RDY     (1u << 0)
#define NVME_CSTS_CFS     (1u << 1)
#define NVME_CSTS_SHST    (3u << 2)
#define NVME_CSTS_SHST_DONE (2u << 2)

/* Opcodes */
#define NVME_ADM_DELETE_SQ 0x00u
#define NVME_ADM_CREATE_SQ 0x01u
#define NVME_ADM_DELETE_CQ 0x04u
#define NVME_ADM_CREATE_CQ 0x05u
#define NVME_ADM_IDENTIFY  0x06u
#define NVME_IO_FLUSH      0x00u
#define NVME_IO_WRITE      0x01u
#define NVME_IO_READ       0x02u

/* DMA frames the caller provides (4 KiB aligned, nonzero) */
enum { NVME_F_ASQ, NVME_F_ACQ, NVME_F_IOSQ, NVME_F_IOCQ, NVME_F_IDENT, NVME_F_PRPL, NVME_F_COUNT };

typedef uint32_t (*NvmeRead32)(void *ctx, uint32_t off);
typedef void (*NvmeWrite32)(void *ctx, uint32_t off, uint32_t val);

typedef struct {
    NvmeRead32 rd;
    NvmeWrite32 wr;
    void *ctx;
} NvmeRegs;

typedef struct {
    uint64_t sq_pa, cq_pa;
    uint16_t qid, depth;
    uint16_t sq_tail, cq_head;
    uint16_t next_cid;
    uint8_t phase;
} NvmeQueue;

typedef struct {
    NvmeRegs regs;
    uint64_t hhdm;                    /* virtual address of physical 0 (queues, buffers) */
    uint64_t frames[NVME_F_COUNT];
    uint32_t spin_limit;
    /* filled in by the driver */
    uint32_t db_stride;               /* bytes between doorbells */
    uint32_t max_xfer;                /* bytes per command (MDTS, capped) */
    uint32_t nn;                      /* namespaces reported by the controller */
    uint32_t nsid;                    /* namespace in use (1) */
    uint64_t nsze;                    /* namespace size in logical blocks */
    uint32_t lba_size;                /* bytes per logical block */
    char model[41];
    NvmeQueue admin, io;
    bool ready;                       /* enabled, I/O queues created */
    bool failed;                      /* lost track of a queue: re-init needed */
    uint16_t last_status;             /* status field (SC, SCT, ...) of the last failed command */
} NvmeCtrl;

/* Disable, program the admin queue, enable, IDENTIFY controller and
 * namespace 1, create one I/O completion and submission queue.
 * STATUS_ERR_HW_FAULT: controller fatal status, no NVM command set, 4 KiB
 * pages unsupported, no namespace, or a failed admin command.
 * STATUS_ERR_ARG: bad frames/spin limit, or a namespace format this driver
 * does not support (metadata, block size outside 512..4096). */
StatusCode nvme_init(NvmeCtrl *c);

/* count logical blocks at lba, to (write=false) or from (write=true) the
 * frames in order. STATUS_ERR_OVERFLOW past the end of the namespace;
 * STATUS_ERR_ARG for a transfer larger than max_xfer or the frame list. */
StatusCode nvme_rw(NvmeCtrl *c, uint64_t lba, uint32_t count, const uint64_t *frames,
                   uint32_t nframes, bool write);

StatusCode nvme_flush(NvmeCtrl *c);

/* Delete the I/O queues, normal shutdown (CC.SHN), then disable. */
StatusCode nvme_shutdown(NvmeCtrl *c);

#endif /* MAAT_NVME_H */
