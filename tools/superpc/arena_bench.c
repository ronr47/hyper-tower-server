#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "laminar_ring.h"
#include "linum_arena.h"

#define SLAB_BYTES (1U << 21)
#define RING_CAP   1024U
#define ITERS      (1U << 20)

static inline uint64_t rdtsc_now(void) {
    uint32_t lo = 0, hi = 0;
    __asm__ __volatile__("rdtsc" : "=a"(lo), "=d"(hi));
    return ((uint64_t)hi << 32) | lo;
}

int main(void) {
    uint8_t *slab = aligned_alloc(64, SLAB_BYTES);
    if (!slab) {
        return 1;
    }

    struct linum_arena arena = {
        .slab_base = slab,
        .slab_capacity = SLAB_BYTES,
        .bump_offset = 0,
    };

    uint8_t *ring_mem = arena_take(&arena, 64U * RING_CAP, 64U);
    if (!ring_mem) {
        free(slab);
        return 2;
    }

    struct laminar_ring ring = {
        .write_cursor = 0,
        .read_cursor = 0,
        .capacity_minus_one = RING_CAP - 1U,
        .slot_stride = 64U,
        .slots_base = ring_mem,
    };

    uint64_t msg[8] = {0x42, 1, 2, 3, 4, 5, 6, 7};
    uint64_t t0 = rdtsc_now();
    uint64_t pushed = 0;

    for (uint64_t i = 0; i < ITERS; ++i) {
        msg[0] = i;
        if (ring_push(&ring, msg, sizeof(msg))) {
            pushed++;
        } else {
            uint64_t r = atomic_load_explicit(&ring.read_cursor, memory_order_relaxed);
            atomic_store_explicit(&ring.read_cursor, r + 1U, memory_order_release);
            if (ring_push(&ring, msg, sizeof(msg))) {
                pushed++;
            }
        }
    }

    uint64_t dt = rdtsc_now() - t0;
    arena_reset(&arena);
    free(slab);

    printf("ARENA_RING_BENCH ITERS=%u PUSHED=%" PRIu64 " TSC_TOTAL=%" PRIu64 " TSC_PER_OP=%.2f\n",
           ITERS, pushed, dt, (double)dt / (double)ITERS);
    return (pushed == ITERS) ? LINUM_TRUTH_OK : 3;
}
