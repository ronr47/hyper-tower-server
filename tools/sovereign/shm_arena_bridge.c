#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#define SHM_ARENA_NAME "/sovereign_vortex_ring_v1"
#define RING_CAPACITY  1024U
/* "VRT2": slots carry a sequence stamp. "VRT1" rings did not, and are reinitialised. */
#define RING_MAGIC     0x56525432U

/* state_flags is 0 while a slot is being written, then (seq << 1) | 1. Bit 0 means ready;
 * the rest lets a reader check that the slot still holds the entry it asked for.
 * Writers must not lag each other by a whole lap of the ring. */
#define SLOT_STAMP(seq) (((seq) << 1) | 1ULL)

typedef struct {
    _Atomic uint64_t total_packets;
    _Atomic uint64_t dropped_packets;
    _Atomic uint64_t total_bytes;
    _Atomic uint64_t state_flags;
} __attribute__((aligned(8))) metric_slot_t;

typedef struct {
    uint32_t magic;
    uint32_t capacity;
    _Atomic uint64_t head;
    metric_slot_t slots[RING_CAPACITY];
} shared_ring_t;

static shared_ring_t *open_shared_ring(void) {
    int fd = shm_open(SHM_ARENA_NAME, O_CREAT | O_RDWR, 0600);
    if (fd < 0) {
        perror("shm_open");
        return NULL;
    }
    if (ftruncate(fd, (off_t)sizeof(shared_ring_t)) != 0) {
        perror("ftruncate");
        close(fd);
        return NULL;
    }
    void *ptr = mmap(NULL, sizeof(shared_ring_t), PROT_READ | PROT_WRITE,
                     MAP_SHARED, fd, 0);
    close(fd);
    if (ptr == MAP_FAILED) {
        perror("mmap");
        return NULL;
    }
    shared_ring_t *r = (shared_ring_t *)ptr;
    if (r->magic != RING_MAGIC) {
        memset(r, 0, sizeof(*r));
        r->capacity = RING_CAPACITY;
        atomic_init(&r->head, 0);
        atomic_thread_fence(memory_order_release);
        r->magic = RING_MAGIC;
    }
    return r;
}

int main(int argc, char **argv) {
    const char *op = (argc > 1) ? argv[1] : "push";
    uint64_t count = (argc > 2) ? strtoull(argv[2], NULL, 10) : 4ULL;
    if (count == 0) count = 1ULL;
    if (count > 10000ULL) count = 10000ULL;

    if (strcmp(op, "unlink") == 0) {
        if (shm_unlink(SHM_ARENA_NAME) == 0) {
            printf("unlinked %s\n", SHM_ARENA_NAME);
        } else {
            perror("shm_unlink");
        }
        return 0;
    }

    shared_ring_t *r = open_shared_ring();
    if (!r) return 1;

    if (strcmp(op, "inspect") == 0) {
        uint64_t h = atomic_load_explicit(&r->head, memory_order_acquire);
        uint64_t idx = (h > 0) ? ((h - 1ULL) % RING_CAPACITY) : 0ULL;
        const metric_slot_t *s = &r->slots[idx];
        printf("shm=%s cap=%u head=%" PRIu64 " pkts=%" PRIu64 " bytes=%" PRIu64 " flags=%" PRIu64 "\n",
               SHM_ARENA_NAME, r->capacity, h, atomic_load(&s->total_packets), atomic_load(&s->total_bytes),
               atomic_load(&s->state_flags) & UINT64_C(1));
    } else {
        for (uint64_t i = 0; i < count; i++) {
            uint64_t seq = atomic_fetch_add_explicit(&r->head, 1ULL, memory_order_acq_rel);
            metric_slot_t *s = &r->slots[seq % RING_CAPACITY];
            uint64_t packets = (seq + 1ULL) * 64ULL;
            atomic_store_explicit(&s->state_flags, 0ULL, memory_order_relaxed);
            atomic_thread_fence(memory_order_release);
            atomic_store_explicit(&s->total_packets, packets, memory_order_relaxed);
            atomic_store_explicit(&s->dropped_packets, 0ULL, memory_order_relaxed);
            atomic_store_explicit(&s->total_bytes, packets * 1500ULL, memory_order_relaxed);
            atomic_store_explicit(&s->state_flags, SLOT_STAMP(seq), memory_order_release);
        }
        printf("pushed=%" PRIu64 " head=%" PRIu64 "\n",
               count, atomic_load_explicit(&r->head, memory_order_acquire));
    }

    munmap(r, sizeof(*r));
    return 0;
}
