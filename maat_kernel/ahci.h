/* ahci.h — polled AHCI (SATA) driver: port discovery, IDENTIFY, LBA48 DMA.
 *
 * Registers are reached through caller-supplied accessors, so the same code
 * runs against UC-mapped MMIO in the kernel and a fake HBA in host tests.
 * Data buffers are lists of 4 KiB frames (one PRDT entry per frame), so a
 * transfer never needs physically contiguous memory.
 *
 * Port DMA area: one 4 KiB frame (dma_pa), laid out as
 *   0x000  command list, 32 headers x 32 B (only slot 0 is used)
 *   0x400  received-FIS area, 256 B
 *   0x500  slot 0 command table: 128 B (CFIS/ACMD) + AHCI_MAX_PRDT x 16 B
 *
 * Single slot, single CPU, no interrupts. Timeouts are counted in register
 * polls (spin_limit), not wall time.
 */
#ifndef MAAT_AHCI_H
#define MAAT_AHCI_H

#include "storage_and_elf.h"

#define AHCI_SECTOR      512u
#define AHCI_FRAME       4096u
#define AHCI_MAX_PRDT    16u            /* frames per command: 64 KiB */
#define AHCI_MAX_COUNT   0xFFFFu        /* sectors per command (0 would mean 65536) */
#define AHCI_SIG_ATA     0x00000101u

/* HBA registers */
#define AHCI_CAP         0x00u
#define AHCI_GHC         0x04u
#define AHCI_PI          0x0Cu
#define AHCI_CAP_S64A    (1u << 31)
#define AHCI_GHC_AE      (1u << 31)

/* Port registers, relative to AHCI_PORT(p) */
#define AHCI_PORT(p)     (0x100u + 0x80u * (uint32_t)(p))
#define AHCI_PxCLB       0x00u
#define AHCI_PxCLBU      0x04u
#define AHCI_PxFB        0x08u
#define AHCI_PxFBU       0x0Cu
#define AHCI_PxIS        0x10u
#define AHCI_PxIE        0x14u
#define AHCI_PxCMD       0x18u
#define AHCI_PxTFD       0x20u
#define AHCI_PxSIG       0x24u
#define AHCI_PxSSTS      0x28u
#define AHCI_PxSERR      0x30u
#define AHCI_PxCI        0x38u

#define AHCI_CMD_ST      (1u << 0)
#define AHCI_CMD_FRE     (1u << 4)
#define AHCI_CMD_FR      (1u << 14)
#define AHCI_CMD_CR      (1u << 15)
#define AHCI_TFD_ERR     (1u << 0)
#define AHCI_TFD_DRQ     (1u << 3)
#define AHCI_TFD_BSY     (1u << 7)
#define AHCI_IS_ERRORS   ((1u << 30) | (1u << 29) | (1u << 28) | (1u << 27))  /* TFES HBFS HBDS IFS */

#define AHCI_CL_OFF      0x000u
#define AHCI_FIS_OFF     0x400u
#define AHCI_CT_OFF      0x500u

#define ATA_IDENTIFY         0xECu
#define ATA_READ_DMA_EXT     0x25u
#define ATA_WRITE_DMA_EXT    0x35u

typedef uint32_t (*AhciRead32)(void *ctx, uint32_t off);
typedef void (*AhciWrite32)(void *ctx, uint32_t off, uint32_t val);

typedef struct {
    AhciRead32 rd;
    AhciWrite32 wr;
    void *ctx;
} AhciRegs;

typedef struct {
    AhciRegs regs;
    uint64_t hhdm;          /* virtual address of physical 0 (DMA area and buffers) */
    uint32_t port;
    uint64_t dma_pa;        /* 4 KiB-aligned frame, layout above */
    uint32_t spin_limit;    /* register polls before STATUS_ERR_HW_TIMEOUT */
    /* filled in by the driver */
    bool s64a;
    bool started;
    uint64_t sectors;       /* from IDENTIFY; 0 until ahci_identify succeeds */
    uint32_t last_tfd;      /* PxTFD after the last failed command */
} AhciPort;

/* Sets GHC.AE and returns the first implemented port with an established
 * link (DET=3, IPM=1) and an ATA signature. STATUS_ERR_HW_FAULT if none. */
StatusCode ahci_find_port(const AhciRegs *r, uint32_t *port_out);

/* Stops the port's engines, programs CLB/FB with the DMA area, clears errors,
 * waits for the device to be idle and starts the command engine. */
StatusCode ahci_port_start(AhciPort *p);

/* Clears ST and FRE and waits for the engines to stop. */
StatusCode ahci_port_stop(AhciPort *p);

/* IDENTIFY DEVICE into the 4 KiB frame buf_pa; sets p->sectors. Only 512-byte
 * logical sectors are supported (STATUS_ERR_ARG otherwise). */
StatusCode ahci_identify(AhciPort *p, uint64_t buf_pa);

/* LBA48 DMA of count sectors at lba, to (write=false) or from (write=true)
 * the frames in order. STATUS_ERR_OVERFLOW if [lba, lba+count) passes the
 * end of the disk; STATUS_ERR_HW_FAULT on a device/HBA error or short
 * transfer; STATUS_ERR_HW_TIMEOUT if the command does not complete. After a
 * fault or timeout the port is restarted, so the next command can run. */
StatusCode ahci_rw(AhciPort *p, uint64_t lba, uint32_t count, const uint64_t *frames,
                   uint32_t nframes, bool write);

#endif /* MAAT_AHCI_H */
