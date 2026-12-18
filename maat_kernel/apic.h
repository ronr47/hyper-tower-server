/* apic.h — legacy 8259 PIC shutdown, local APIC bring-up, and the LAPIC timer
 * calibrated against the 8254 PIT.
 *
 * LAPIC registers go through accessors taking the xAPIC byte offset: the
 * kernel supplies UC MMIO (xAPIC) or MSR 0x800 + off/16 (x2APIC); the host
 * test supplies a fake. Port I/O for the PIC and PIT goes through PortIo.
 *
 * Calibration uses PIT channel 0 in mode 2, read with latch commands, so it
 * needs no speaker gate (port 0x61). PIT channel 0 drives IRQ0, which
 * pic_disable masks, so the PIT never interrupts. All waits are bounded by
 * spin_limit polls. */
#ifndef MAAT_APIC_H
#define MAAT_APIC_H

#include <stdbool.h>
#include <stdint.h>

#include "storage_and_elf.h"

/* xAPIC register offsets */
#define LAPIC_ID          0x020u
#define LAPIC_VERSION     0x030u
#define LAPIC_TPR         0x080u
#define LAPIC_EOI         0x0B0u
#define LAPIC_SVR         0x0F0u
#define LAPIC_ESR         0x280u
#define LAPIC_LVT_CMCI    0x2F0u
#define LAPIC_LVT_TIMER   0x320u
#define LAPIC_LVT_THERMAL 0x330u
#define LAPIC_LVT_PERF    0x340u
#define LAPIC_LVT_LINT0   0x350u
#define LAPIC_LVT_LINT1   0x360u
#define LAPIC_LVT_ERROR   0x370u
#define LAPIC_TIMER_INIT  0x380u
#define LAPIC_TIMER_CUR   0x390u
#define LAPIC_TIMER_DIV   0x3E0u

#define LAPIC_SVR_ENABLE     (1u << 8)
#define LAPIC_LVT_MASKED     (1u << 16)
#define LAPIC_TIMER_PERIODIC (1u << 17)
#define LAPIC_DIV_16         0x3u          /* divide configuration: bus clock / 16 */

#define PIT_HZ            1193182u
#define PIC_VECTOR_BASE   0x20u            /* 8259 vectors after remapping: 0x20..0x2F */

typedef struct {
    uint32_t (*rd)(void *ctx, uint32_t off);
    void (*wr)(void *ctx, uint32_t off, uint32_t val);
    void *ctx;
} LapicRegs;

typedef struct {
    uint8_t (*in8)(void *ctx, uint16_t port);
    void (*out8)(void *ctx, uint16_t port, uint8_t val);
    void *ctx;
} PortIo;

typedef struct {
    LapicRegs regs;
    PortIo io;
    bool x2apic;               /* set by the caller: ID format differs */
    uint32_t spin_limit;       /* poll bound for every wait */
    uint32_t id;               /* APIC ID (xAPIC: bits 31:24 of the register) */
    uint32_t version;          /* version register bits 7:0 */
    uint32_t max_lvt;          /* highest LVT index (version bits 23:16) */
    uint8_t spurious_vec;
    uint32_t ticks_per_ms;     /* timer counts per ms at divide 16; 0 until calibrated */
    bool ready;
} Lapic;

/* x2APIC MSR for an xAPIC register offset. */
uint32_t lapic_x2apic_msr(uint32_t off);

/* Remap both 8259s to vectors 0x20..0x2F and mask every line.
 * STATUS_ERR_HW_FAULT if the mask registers do not read back 0xFF. */
StatusCode pic_disable(const PortIo *io);

/* Wait `ms` milliseconds measured by PIT channel 0 (reprograms it).
 * STATUS_ERR_HW_TIMEOUT if the counter stops moving for spin_limit polls. */
StatusCode pit_wait_ms(const PortIo *io, uint32_t ms, uint32_t spin_limit);

/* Read version and ID, mask every LVT entry, TPR 0, clear ESR, software-
 * enable with `spurious_vec` (low nibble must be 0xF on old CPUs: we require
 * vector >= 32). STATUS_ERR_HW_FAULT for an absent or non-integrated APIC or
 * if SVR does not read back. */
StatusCode lapic_init(Lapic *l, uint8_t spurious_vec);

/* Measure timer counts per ms over `ms` PIT milliseconds (1..50). Leaves the
 * timer stopped and masked. STATUS_ERR_HW_TIMEOUT: PIT not counting;
 * STATUS_ERR_HW_FAULT: LAPIC timer not counting or expired. */
StatusCode lapic_calibrate(Lapic *l, uint32_t ms);

/* Periodic interrupts at `hz` on `vec` (32..254, not the spurious vector).
 * STATUS_ERR_ARG if not calibrated or the period does not fit the counter. */
StatusCode lapic_timer_periodic(Lapic *l, uint8_t vec, uint32_t hz);

/* One interrupt on `vec` after `us` microseconds. */
StatusCode lapic_timer_oneshot(Lapic *l, uint8_t vec, uint32_t us);

/* Mask the timer LVT and stop the counter. */
void lapic_timer_stop(Lapic *l);

/* End of interrupt: call once from every LAPIC-delivered handler except the
 * spurious one. */
void lapic_eoi(const Lapic *l);

#endif /* MAAT_APIC_H */
