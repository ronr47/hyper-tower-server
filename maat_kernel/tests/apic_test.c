/* apic_test.c — hosted tests for apic.c under ASan + UBSan.
 * A simulated clock advances on every port or register access; the fake PIT
 * counts at 1.193182 MHz and the fake LAPIC timer at bus_hz / divide, so
 * calibration can be checked against a known true rate. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "../apic.h"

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

typedef struct {
    uint64_t ns, step_ns;           /* simulated time; advance per access */
    uint64_t accesses;
    /* PIC */
    uint8_t imr[2], vbase[2];
    int icw[2];                     /* next ICW expected after ICW1 (2..4), 0 = OCW */
    bool imr_stuck;
    uint8_t master_data[16];
    int nmaster;
    /* PIT */
    int pit_load;                   /* data bytes still expected after the mode command */
    bool pit_running, pit_stuck;
    uint64_t pit_t0;
    uint16_t latched;
    int pit_phase;
    /* LAPIC */
    uint32_t reg[0x400 / 4];
    uint32_t version_raw, id_raw;
    bool svr_ignore, timer_frozen;
    uint64_t bus_hz, timer_t0;
    int eoi;
} Sim;

static Sim g;

static void tick(void) {
    g.ns += g.step_ns;
    g.accesses++;
}

static uint16_t pit_now(void) {
    if (g.pit_stuck || !g.pit_running) {
        return 0x1234;
    }
    uint64_t t = (g.ns - g.pit_t0) * PIT_HZ / 1000000000ull;
    return (uint16_t)(65536u - (uint32_t)(t % 65536u));   /* 65536 reads as 0 */
}

static uint8_t sim_in8(void *ctx, uint16_t port) {
    (void)ctx;
    tick();
    switch (port) {
    case 0x21: return g.imr_stuck ? 0x00 : g.imr[0];
    case 0xA1: return g.imr_stuck ? 0x00 : g.imr[1];
    case 0x40: {
        uint8_t b = g.pit_phase == 0 ? (uint8_t)g.latched : (uint8_t)(g.latched >> 8);
        g.pit_phase ^= 1;
        return b;
    }
    default: return 0xFF;
    }
}

static void pic_data(int i, uint8_t v) {
    if (i == 0 && g.nmaster < 16) {
        g.master_data[g.nmaster++] = v;
    }
    switch (g.icw[i]) {
    case 2: g.vbase[i] = v; g.icw[i] = 3; break;
    case 3: g.icw[i] = 4; break;
    case 4: g.icw[i] = 0; break;
    default: g.imr[i] = v; break;
    }
}

static void sim_out8(void *ctx, uint16_t port, uint8_t v) {
    (void)ctx;
    tick();
    switch (port) {
    case 0x20: if (v & 0x10) { g.icw[0] = 2; } break;
    case 0xA0: if (v & 0x10) { g.icw[1] = 2; } break;
    case 0x21: pic_data(0, v); break;
    case 0xA1: pic_data(1, v); break;
    case 0x43:
        if (v == 0x34) {
            g.pit_load = 2;
            g.pit_running = false;
        } else if (v == 0x00) {
            g.latched = pit_now();
            g.pit_phase = 0;
        }
        break;
    case 0x40:
        if (g.pit_load > 0 && --g.pit_load == 0) {
            g.pit_running = true;
            g.pit_t0 = g.ns;
        }
        break;
    default: break;
    }
}

static uint32_t timer_cur(void) {
    uint32_t init = g.reg[LAPIC_TIMER_INIT / 4];
    if (init == 0) {
        return 0;
    }
    if (g.timer_frozen) {
        return init;
    }
    uint32_t div = (g.reg[LAPIC_TIMER_DIV / 4] & 0xB) == LAPIC_DIV_16 ? 16u : 2u;
    uint64_t n = (g.ns - g.timer_t0) * (g.bus_hz / div) / 1000000000ull;
    if (n < init) {
        return init - (uint32_t)n;
    }
    return (g.reg[LAPIC_LVT_TIMER / 4] & LAPIC_TIMER_PERIODIC) ? init - (uint32_t)(n % init) : 0;
}

static uint32_t sim_rd(void *ctx, uint32_t off) {
    (void)ctx;
    tick();
    switch (off) {
    case LAPIC_VERSION: return g.version_raw;
    case LAPIC_ID: return g.id_raw;
    case LAPIC_TIMER_CUR: return timer_cur();
    case LAPIC_SVR: return g.svr_ignore ? 0xFF : g.reg[off / 4];
    default: return g.reg[off / 4];
    }
}

static void sim_wr(void *ctx, uint32_t off, uint32_t v) {
    (void)ctx;
    tick();
    if (off == LAPIC_EOI) {
        g.eoi++;
        CHECK(v == 0);
    }
    if (off == LAPIC_TIMER_INIT) {
        g.timer_t0 = g.ns;
    }
    g.reg[off / 4] = v;
}

static const PortIo IO = { sim_in8, sim_out8, NULL };

static void sim_reset(void) {
    memset(&g, 0, sizeof g);
    g.step_ns = 1000;
    g.version_raw = 0x00050014;          /* max LVT 5, version 0x14 */
    g.id_raw = 0x02000000;               /* xAPIC ID 2 */
    g.bus_hz = 1000000000ull;            /* 1 GHz -> 62500 counts/ms at /16 */
    g.imr[0] = g.imr[1] = 0;
}

static Lapic make(void) {
    Lapic l;
    memset(&l, 0, sizeof l);
    l.regs = (LapicRegs){ sim_rd, sim_wr, NULL };
    l.io = IO;
    l.spin_limit = 1000;
    return l;
}

static bool near(uint64_t got, uint64_t want, uint64_t permille) {
    uint64_t d = got > want ? got - want : want - got;
    return d * 1000u <= want * permille;
}

static void test_msr_map(void) {
    CHECK(lapic_x2apic_msr(LAPIC_ID) == 0x802);
    CHECK(lapic_x2apic_msr(LAPIC_EOI) == 0x80B);
    CHECK(lapic_x2apic_msr(LAPIC_LVT_TIMER) == 0x832);
    CHECK(lapic_x2apic_msr(LAPIC_TIMER_DIV) == 0x83E);
}

static void test_pic(void) {
    sim_reset();
    CHECK(pic_disable(&IO) == STATUS_OK);
    CHECK(g.vbase[0] == 0x20 && g.vbase[1] == 0x28 && g.imr[0] == 0xFF && g.imr[1] == 0xFF);
    CHECK(g.nmaster == 4 && g.master_data[0] == 0x20 && g.master_data[1] == 0x04 &&
          g.master_data[2] == 0x01 && g.master_data[3] == 0xFF);
    sim_reset();
    g.imr_stuck = true;
    CHECK(pic_disable(&IO) == STATUS_ERR_HW_FAULT);
    CHECK(pic_disable(NULL) == STATUS_ERR_ARG);
}

static void test_pit_wait(void) {
    sim_reset();
    uint64_t t0 = g.ns;
    CHECK(pit_wait_ms(&IO, 10, 1000) == STATUS_OK);
    CHECK(near(g.ns - t0, 10000000u, 5));                 /* 10 ms within 0.5% */
    sim_reset();
    t0 = g.ns;
    CHECK(pit_wait_ms(&IO, 120, 1000) == STATUS_OK);      /* spans one 65536-tick wrap */
    CHECK(near(g.ns - t0, 120000000u, 5));
    sim_reset();
    g.pit_stuck = true;
    CHECK(pit_wait_ms(&IO, 10, 500) == STATUS_ERR_HW_TIMEOUT && g.accesses < 500u * 4u + 20u);
    CHECK(pit_wait_ms(&IO, 0, 500) == STATUS_ERR_ARG);
    CHECK(pit_wait_ms(&IO, 10, 0) == STATUS_ERR_ARG);
}

static void test_init(void) {
    sim_reset();
    Lapic l = make();
    CHECK(lapic_init(&l, 0xFF) == STATUS_OK && l.ready && l.id == 2 && l.version == 0x14 && l.max_lvt == 5);
    CHECK(g.reg[LAPIC_SVR / 4] == (LAPIC_SVR_ENABLE | 0xFF) && g.reg[LAPIC_TPR / 4] == 0);
    CHECK(g.reg[LAPIC_LVT_TIMER / 4] == LAPIC_LVT_MASKED && g.reg[LAPIC_LVT_LINT0 / 4] == LAPIC_LVT_MASKED &&
          g.reg[LAPIC_LVT_LINT1 / 4] == LAPIC_LVT_MASKED && g.reg[LAPIC_LVT_ERROR / 4] == LAPIC_LVT_MASKED &&
          g.reg[LAPIC_LVT_PERF / 4] == LAPIC_LVT_MASKED && g.reg[LAPIC_LVT_THERMAL / 4] == LAPIC_LVT_MASKED);
    CHECK(g.reg[LAPIC_LVT_CMCI / 4] == 0);                /* not implemented with max LVT 5 */
    sim_reset();
    g.version_raw = 0x00060015;
    l = make();
    CHECK(lapic_init(&l, 0xEF) == STATUS_OK && g.reg[LAPIC_LVT_CMCI / 4] == LAPIC_LVT_MASKED);
    sim_reset();
    g.id_raw = 0x00000107;
    l = make();
    l.x2apic = true;
    CHECK(lapic_init(&l, 0xFF) == STATUS_OK && l.id == 0x107);

    sim_reset();
    g.version_raw = 0xFFFFFFFF;                           /* nothing there */
    l = make();
    CHECK(lapic_init(&l, 0xFF) == STATUS_ERR_HW_FAULT && !l.ready);
    sim_reset();
    g.version_raw = 0x00030003;                           /* external 82489DX */
    l = make();
    CHECK(lapic_init(&l, 0xFF) == STATUS_ERR_HW_FAULT);
    sim_reset();
    g.svr_ignore = true;
    l = make();
    CHECK(lapic_init(&l, 0xFF) == STATUS_ERR_HW_FAULT && !l.ready);
    sim_reset();
    l = make();
    CHECK(lapic_init(&l, 31) == STATUS_ERR_ARG);
    CHECK(lapic_init(NULL, 0xFF) == STATUS_ERR_ARG);
}

static void test_calibrate(void) {
    const uint64_t buses[3] = { 1000000000ull, 100000000ull, 200000000ull };
    const uint64_t steps[3] = { 200, 1000, 20000 };
    for (int b = 0; b < 3; b++) {
        for (int s = 0; s < 3; s++) {
            sim_reset();
            g.bus_hz = buses[b];
            g.step_ns = steps[s];
            Lapic l = make();
            CHECK(lapic_init(&l, 0xFF) == STATUS_OK);
            StatusCode rc = lapic_calibrate(&l, 20);
            uint64_t want = buses[b] / 16u / 1000u;
            if (rc != STATUS_OK || !near(l.ticks_per_ms, want, 10)) {
                g_fail++;
                fprintf(stderr, "FAIL calibrate bus=%llu step=%llu: rc=%d got=%u want=%llu\n",
                        (unsigned long long)buses[b], (unsigned long long)steps[s], rc, l.ticks_per_ms,
                        (unsigned long long)want);
            } else {
                g_pass++;
            }
            CHECK(g.reg[LAPIC_TIMER_INIT / 4] == 0 && (g.reg[LAPIC_LVT_TIMER / 4] & LAPIC_LVT_MASKED));
        }
    }
    /* Coarse polling (as under a slow hypervisor): 300 us per access. Both
     * clocks must be read over the same window, and the rate taken from the
     * measured PIT time, not the requested 20 ms. */
    const uint64_t coarse[3] = { 300000, 700000, 1900000 };
    Lapic l;
    for (int s = 0; s < 3; s++) {
        sim_reset();
        g.step_ns = coarse[s];
        l = make();
        CHECK(lapic_init(&l, 0xFF) == STATUS_OK && lapic_calibrate(&l, 20) == STATUS_OK);
        CHECK(near(l.ticks_per_ms, 62500, 2));                 /* within 0.2% */
    }

    sim_reset();
    l = make();
    CHECK(lapic_calibrate(&l, 20) == STATUS_ERR_ARG);     /* not initialised */
    CHECK(lapic_init(&l, 0xFF) == STATUS_OK);
    CHECK(lapic_calibrate(&l, 0) == STATUS_ERR_ARG && lapic_calibrate(&l, 51) == STATUS_ERR_ARG);
    g.pit_stuck = true;
    CHECK(lapic_calibrate(&l, 20) == STATUS_ERR_HW_TIMEOUT && l.ticks_per_ms == 0 &&
          g.reg[LAPIC_TIMER_INIT / 4] == 0);
    g.pit_stuck = false;
    g.timer_frozen = true;
    CHECK(lapic_calibrate(&l, 20) == STATUS_ERR_HW_FAULT && l.ticks_per_ms == 0);
    g.timer_frozen = false;
    g.bus_hz = 4000000000000ull;                          /* counter runs out within 20 ms */
    CHECK(lapic_calibrate(&l, 20) == STATUS_ERR_HW_FAULT && l.ticks_per_ms == 0);
}

static void test_timer_modes(void) {
    sim_reset();
    Lapic l = make();
    CHECK(lapic_init(&l, 0xFF) == STATUS_OK);
    CHECK(lapic_timer_periodic(&l, 0x40, 1000) == STATUS_ERR_ARG);   /* not calibrated */
    CHECK(lapic_calibrate(&l, 10) == STATUS_OK);
    uint32_t t = l.ticks_per_ms;
    CHECK(lapic_timer_periodic(&l, 0x40, 1000) == STATUS_OK);
    CHECK(g.reg[LAPIC_LVT_TIMER / 4] == (0x40u | LAPIC_TIMER_PERIODIC) && g.reg[LAPIC_TIMER_INIT / 4] == t &&
          g.reg[LAPIC_TIMER_DIV / 4] == LAPIC_DIV_16);
    /* Periodic: the counter reloads instead of stopping at 0. */
    g.ns += 3500000;                                      /* 3.5 periods */
    uint32_t cur = timer_cur();
    CHECK(cur > 0 && cur <= t && near(cur, t / 2, 50));
    CHECK(lapic_timer_periodic(&l, 0x40, 100) == STATUS_OK && g.reg[LAPIC_TIMER_INIT / 4] == t * 10u);
    CHECK(lapic_timer_periodic(&l, 0x40, 0) == STATUS_ERR_ARG);
    CHECK(lapic_timer_periodic(&l, 0x40, 1000000000u) == STATUS_ERR_ARG);   /* period rounds to 0 */
    CHECK(lapic_timer_periodic(&l, 31, 1000) == STATUS_ERR_ARG);
    CHECK(lapic_timer_periodic(&l, 0xFF, 1000) == STATUS_ERR_ARG);          /* spurious vector */

    CHECK(lapic_timer_oneshot(&l, 0x41, 5000) == STATUS_OK);
    CHECK(g.reg[LAPIC_LVT_TIMER / 4] == 0x41u && g.reg[LAPIC_TIMER_INIT / 4] == t * 5u);
    g.ns += 6000000;
    CHECK(timer_cur() == 0);                              /* one-shot: stays at 0 */
    CHECK(lapic_timer_oneshot(&l, 0x41, 0) == STATUS_ERR_ARG);
    Lapic slow = l;
    slow.ticks_per_ms = 100;
    CHECK(lapic_timer_oneshot(&slow, 0x41, 1) == STATUS_ERR_ARG);           /* rounds to 0 counts */

    lapic_timer_stop(&l);
    CHECK(g.reg[LAPIC_LVT_TIMER / 4] == LAPIC_LVT_MASKED && g.reg[LAPIC_TIMER_INIT / 4] == 0);
    int e = g.eoi;
    lapic_eoi(&l);
    CHECK(g.eoi == e + 1);
}

int main(void) {
    test_msr_map();
    test_pic();
    test_pit_wait();
    test_init();
    test_calibrate();
    test_timer_modes();
    printf("apic_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail != 0;
}
