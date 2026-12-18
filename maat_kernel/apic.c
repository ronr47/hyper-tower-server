/* apic.c — see apic.h. */
#include "apic.h"

#define PIC1_CMD   0x20u
#define PIC1_DATA  0x21u
#define PIC2_CMD   0xA0u
#define PIC2_DATA  0xA1u
#define PIT_CH0    0x40u
#define PIT_CMD    0x43u
#define IO_DELAY   0x80u

uint32_t lapic_x2apic_msr(uint32_t off) {
    return 0x800u + (off >> 4);
}

static void out8(const PortIo *io, uint16_t port, uint8_t v) {
    io->out8(io->ctx, port, v);
}

static uint8_t in8(const PortIo *io, uint16_t port) {
    return io->in8(io->ctx, port);
}

static void pic_out(const PortIo *io, uint16_t port, uint8_t v) {
    out8(io, port, v);
    out8(io, IO_DELAY, 0);              /* old PICs need time between ICWs */
}

StatusCode pic_disable(const PortIo *io) {
    if (!io || !io->in8 || !io->out8) {
        return STATUS_ERR_ARG;
    }
    pic_out(io, PIC1_CMD, 0x11);        /* ICW1: init, ICW4 follows */
    pic_out(io, PIC2_CMD, 0x11);
    pic_out(io, PIC1_DATA, PIC_VECTOR_BASE);       /* ICW2: vector base */
    pic_out(io, PIC2_DATA, PIC_VECTOR_BASE + 8u);
    pic_out(io, PIC1_DATA, 0x04);       /* ICW3: slave on IRQ2 */
    pic_out(io, PIC2_DATA, 0x02);       /* ICW3: cascade identity */
    pic_out(io, PIC1_DATA, 0x01);       /* ICW4: 8086 mode */
    pic_out(io, PIC2_DATA, 0x01);
    pic_out(io, PIC1_DATA, 0xFF);       /* OCW1: mask everything */
    pic_out(io, PIC2_DATA, 0xFF);
    return in8(io, PIC1_DATA) == 0xFF && in8(io, PIC2_DATA) == 0xFF ? STATUS_OK : STATUS_ERR_HW_FAULT;
}

/* Channel 0, lo/hi access, mode 2 (rate generator), reload 65536. */
static void pit_start(const PortIo *io) {
    out8(io, PIT_CMD, 0x34);
    out8(io, PIT_CH0, 0);
    out8(io, PIT_CH0, 0);
}

static uint16_t pit_read(const PortIo *io) {
    out8(io, PIT_CMD, 0x00);            /* latch channel 0 */
    uint8_t lo = in8(io, PIT_CH0);
    uint8_t hi = in8(io, PIT_CH0);
    return (uint16_t)(lo | (hi << 8));
}

static uint32_t rd(const Lapic *l, uint32_t off);

/* Poll the PIT until `target` ticks have elapsed; *elapsed receives the count.
 * If `l` is given, its timer counter is sampled right after the first and the
 * last PIT read, so both clocks are measured over the same window. */
static StatusCode pit_wait_ticks(const PortIo *io, uint64_t target, uint32_t spin_limit,
                                 uint64_t *elapsed, const Lapic *l, uint32_t *c0, uint32_t *c1) {
    pit_start(io);
    uint16_t prev = pit_read(io);
    if (l) {
        *c0 = rd(l, LAPIC_TIMER_CUR);
    }
    uint64_t done = 0;
    uint32_t still = 0;
    while (done < target) {
        uint16_t cur = pit_read(io);
        /* Down-counter that reloads at 65536 (read as 0): ticks since prev. */
        uint32_t d = (uint16_t)(prev - cur);
        if (d == 0) {
            if (++still >= spin_limit) {
                return STATUS_ERR_HW_TIMEOUT;
            }
            continue;
        }
        still = 0;
        done += d;
        prev = cur;
    }
    if (l) {
        *c1 = rd(l, LAPIC_TIMER_CUR);
    }
    if (elapsed) {
        *elapsed = done;
    }
    return STATUS_OK;
}

StatusCode pit_wait_ms(const PortIo *io, uint32_t ms, uint32_t spin_limit) {
    if (!io || !io->in8 || !io->out8 || spin_limit == 0 || ms == 0 || ms > 60000u) {
        return STATUS_ERR_ARG;
    }
    return pit_wait_ticks(io, (uint64_t)ms * PIT_HZ / 1000u, spin_limit, NULL, NULL, NULL, NULL);
}

static uint32_t rd(const Lapic *l, uint32_t off) {
    return l->regs.rd(l->regs.ctx, off);
}

static void wr(const Lapic *l, uint32_t off, uint32_t v) {
    l->regs.wr(l->regs.ctx, off, v);
}

StatusCode lapic_init(Lapic *l, uint8_t spurious_vec) {
    if (!l || !l->regs.rd || !l->regs.wr || spurious_vec < 32u) {
        return STATUS_ERR_ARG;
    }
    l->ready = false;
    l->ticks_per_ms = 0;
    uint32_t v = rd(l, LAPIC_VERSION);
    l->version = v & 0xFFu;
    l->max_lvt = (v >> 16) & 0xFFu;
    /* Integrated APICs report 0x10..0x15; 0xFF / all-ones means nothing there. */
    if (v == 0xFFFFFFFFu || l->version < 0x10u || l->version > 0x1Fu || l->max_lvt < 3u) {
        return STATUS_ERR_HW_FAULT;
    }
    uint32_t id = rd(l, LAPIC_ID);
    l->id = l->x2apic ? id : id >> 24;

    /* Mask every LVT entry this APIC implements (index 3 = timer ... ). */
    wr(l, LAPIC_LVT_TIMER, LAPIC_LVT_MASKED);
    wr(l, LAPIC_TIMER_INIT, 0);
    wr(l, LAPIC_LVT_LINT0, LAPIC_LVT_MASKED);
    wr(l, LAPIC_LVT_LINT1, LAPIC_LVT_MASKED);
    wr(l, LAPIC_LVT_ERROR, LAPIC_LVT_MASKED);
    if (l->max_lvt >= 4u) {
        wr(l, LAPIC_LVT_PERF, LAPIC_LVT_MASKED);
    }
    if (l->max_lvt >= 5u) {
        wr(l, LAPIC_LVT_THERMAL, LAPIC_LVT_MASKED);
    }
    if (l->max_lvt >= 6u) {
        wr(l, LAPIC_LVT_CMCI, LAPIC_LVT_MASKED);
    }
    wr(l, LAPIC_ESR, 0);                /* write twice: the first arms, the second clears */
    wr(l, LAPIC_ESR, 0);
    wr(l, LAPIC_TPR, 0);
    wr(l, LAPIC_SVR, LAPIC_SVR_ENABLE | spurious_vec);
    if ((rd(l, LAPIC_SVR) & 0x1FFu) != (LAPIC_SVR_ENABLE | spurious_vec)) {
        return STATUS_ERR_HW_FAULT;
    }
    l->spurious_vec = spurious_vec;
    l->ready = true;
    return STATUS_OK;
}

StatusCode lapic_calibrate(Lapic *l, uint32_t ms) {
    if (!l || !l->ready || !l->io.in8 || !l->io.out8 || l->spin_limit == 0 || ms == 0 || ms > 50u) {
        return STATUS_ERR_ARG;
    }
    l->ticks_per_ms = 0;
    wr(l, LAPIC_TIMER_DIV, LAPIC_DIV_16);
    wr(l, LAPIC_LVT_TIMER, LAPIC_LVT_MASKED);           /* one-shot, masked: counts, never fires */
    wr(l, LAPIC_TIMER_INIT, 0xFFFFFFFFu);
    uint64_t pit = 0;
    uint32_t c0 = 0, c1 = 0;
    StatusCode rc = pit_wait_ticks(&l->io, (uint64_t)ms * PIT_HZ / 1000u, l->spin_limit, &pit, l, &c0, &c1);
    wr(l, LAPIC_TIMER_INIT, 0);
    if (rc != STATUS_OK) {
        return rc;
    }
    uint64_t used = c0 > c1 ? (uint64_t)c0 - c1 : 0;
    if (c1 == 0 || used == 0 || pit == 0) {
        return STATUS_ERR_HW_FAULT;                       /* expired, or not counting */
    }
    uint64_t per_ms = used * PIT_HZ / (pit * 1000u);
    if (per_ms == 0 || per_ms > 0xFFFFFFFFull / 1000u) {
        return STATUS_ERR_HW_FAULT;
    }
    l->ticks_per_ms = (uint32_t)per_ms;
    return STATUS_OK;
}

static bool vec_ok(const Lapic *l, uint8_t vec) {
    return vec >= 32u && vec != 0xFFu && vec != l->spurious_vec;
}

static StatusCode timer_start(Lapic *l, uint8_t vec, uint64_t count, bool periodic) {
    if (count == 0 || count > 0xFFFFFFFFull) {
        return STATUS_ERR_ARG;
    }
    wr(l, LAPIC_TIMER_INIT, 0);
    wr(l, LAPIC_TIMER_DIV, LAPIC_DIV_16);
    wr(l, LAPIC_LVT_TIMER, vec | (periodic ? LAPIC_TIMER_PERIODIC : 0u));
    wr(l, LAPIC_TIMER_INIT, (uint32_t)count);
    return STATUS_OK;
}

StatusCode lapic_timer_periodic(Lapic *l, uint8_t vec, uint32_t hz) {
    if (!l || !l->ready || l->ticks_per_ms == 0 || !vec_ok(l, vec) || hz == 0) {
        return STATUS_ERR_ARG;
    }
    return timer_start(l, vec, (uint64_t)l->ticks_per_ms * 1000u / hz, true);
}

StatusCode lapic_timer_oneshot(Lapic *l, uint8_t vec, uint32_t us) {
    if (!l || !l->ready || l->ticks_per_ms == 0 || !vec_ok(l, vec) || us == 0) {
        return STATUS_ERR_ARG;
    }
    return timer_start(l, vec, (uint64_t)l->ticks_per_ms * us / 1000u, false);
}

void lapic_timer_stop(Lapic *l) {
    if (l && l->regs.wr) {
        wr(l, LAPIC_LVT_TIMER, LAPIC_LVT_MASKED);
        wr(l, LAPIC_TIMER_INIT, 0);
    }
}

void lapic_eoi(const Lapic *l) {
    wr(l, LAPIC_EOI, 0);
}
