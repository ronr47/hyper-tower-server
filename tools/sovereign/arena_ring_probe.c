#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#define ARENA_BYTES (64U * 1024U)
#define SLOT_STRIDE 32U
#define MAX_SLOTS   (ARENA_BYTES / SLOT_STRIDE)

typedef struct {
    uint64_t seq;
    uint64_t offset;
    uint64_t bytes;
    uint64_t flags;
} __attribute__((aligned(8))) metric_frame_t;

_Static_assert(sizeof(metric_frame_t) == SLOT_STRIDE, "frame must match stride");

static void *map_arena(size_t len) {
    void *p = mmap(NULL, len, PROT_READ | PROT_WRITE,
                   MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) {
        perror("mmap");
        return NULL;
    }
    return p;
}

int main(void) {
    uint8_t *ring = (uint8_t *)map_arena(ARENA_BYTES);
    if (!ring) return 1;

    _Atomic uint64_t head;
    atomic_init(&head, 0);

    for (uint32_t i = 0; i < 8; i++) {
        uint64_t slot = atomic_fetch_add_explicit(&head, 1, memory_order_acq_rel) % MAX_SLOTS;
        metric_frame_t *f = (metric_frame_t *)(void *)(ring + (slot * SLOT_STRIDE));
        f->seq = i + 1U;
        f->offset = (uint64_t)i * 4096U;
        f->bytes = 128U;
        f->flags = 1U;
    }

    uint64_t total = atomic_load_explicit(&head, memory_order_acquire);
    const metric_frame_t *last = (const metric_frame_t *)(const void *)(ring + (((total - 1U) % MAX_SLOTS) * SLOT_STRIDE));
    printf("arena=%p slots=%u published=%" PRIu64 " last_seq=%" PRIu64 " last_off=0x%" PRIx64 "\n",
           (void *)ring, MAX_SLOTS, total, last->seq, last->offset);

    munmap(ring, ARENA_BYTES);
    return 0;
}
