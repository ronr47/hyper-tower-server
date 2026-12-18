#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdalign.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sched.h>
#include <time.h>
#include <unistd.h>

#define CACHELINE_SZ     64u
#define ARENA_SLOTS      1024u
#define RING_CAP         256u
#define IO_ALIGN_SZ      4096u
#define WAL_MAGIC        0x50554C53u /* "PULS" */

typedef enum {
    RING_POP_OK       = 0,
    RING_POP_EMPTY    = 1,
    RING_POP_INFLIGHT = 2  /* Slot claimed by producer, generation not yet published */
} RingPopStatus;

typedef struct {
    alignas(CACHELINE_SZ) _Atomic uint64_t generation;
    uint64_t tick;
    uint64_t nsec_delta;
    int64_t  q16_value;
    uint32_t lane_id;
    uint32_t flags;
} PulseSlot;
_Static_assert(sizeof(PulseSlot) == 64, "PulseSlot must occupy exactly one 64B cache line");

typedef struct {
    alignas(CACHELINE_SZ) _Atomic uint64_t head;
    alignas(CACHELINE_SZ) _Atomic uint64_t tail;
    PulseSlot slots[RING_CAP];
} LockFreeRing;

typedef struct {
    alignas(IO_ALIGN_SZ) uint8_t io_buf[IO_ALIGN_SZ];
    LockFreeRing ring;
    PulseSlot pool[ARENA_SLOTS];
    _Atomic uint64_t total_ticks;
    _Atomic uint64_t dropped_ticks;
    _Atomic uint64_t budget_breaches;
    _Atomic bool     stop_flag;
} SuperPcArena;

typedef struct {
    SuperPcArena *arena;
    uint32_t lane_id;
    uint64_t budget_ns;
    uint64_t epochs;
} WorkerArgs;

/* Tool 1: Lock-Free MPMC-Safe Telemetry Ring Push (CAS-reserved slot) */
bool ring_push_slot(LockFreeRing *ring, const PulseSlot *src) {
    if (!ring || !src) return false;
    for (;;) {
        uint64_t h = atomic_load_explicit(&ring->head, memory_order_relaxed);
        uint64_t t = atomic_load_explicit(&ring->tail, memory_order_acquire);
        if ((h - t) >= RING_CAP) {
            return false;
        }
        if (atomic_compare_exchange_weak_explicit(
                &ring->head, &h, h + 1u,
                memory_order_acq_rel, memory_order_relaxed)) {
            uint64_t idx = h & (RING_CAP - 1u);
            PulseSlot *dst = &ring->slots[idx];
            dst->tick = src->tick;
            dst->nsec_delta = src->nsec_delta;
            dst->q16_value = src->q16_value;
            dst->lane_id = src->lane_id;
            dst->flags = src->flags;
            atomic_store_explicit(&dst->generation, h + 1u, memory_order_release);
            return true;
        }
    }
}

/* Tool 1b: Lock-Free Ring Pop distinguishing EMPTY vs INFLIGHT */
RingPopStatus ring_pop_slot_status(LockFreeRing *ring, PulseSlot *out) {
    if (!ring || !out) return RING_POP_EMPTY;
    uint64_t t = atomic_load_explicit(&ring->tail, memory_order_relaxed);
    uint64_t h = atomic_load_explicit(&ring->head, memory_order_acquire);
    if (t == h) {
        return RING_POP_EMPTY;
    }
    uint64_t idx = t & (RING_CAP - 1u);
    PulseSlot *src = &ring->slots[idx];
    uint64_t g1 = atomic_load_explicit(&src->generation, memory_order_acquire);
    if (g1 != t + 1u) {
        return RING_POP_INFLIGHT;
    }
    out->tick = src->tick;
    out->nsec_delta = src->nsec_delta;
    out->q16_value = src->q16_value;
    out->lane_id = src->lane_id;
    out->flags = src->flags;
    out->generation = g1;
    uint64_t g2 = atomic_load_explicit(&src->generation, memory_order_acquire);
    if (g1 != g2) {
        return RING_POP_INFLIGHT;
    }
    atomic_store_explicit(&ring->tail, t + 1u, memory_order_release);
    return RING_POP_OK;
}

bool ring_pop_slot(LockFreeRing *ring, PulseSlot *out) {
    return ring_pop_slot_status(ring, out) == RING_POP_OK;
}

#ifndef BUILD_SHARED_LIB

static uint64_t now_ns_monotonic(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static uint32_t fnv1a_32(const void *data, size_t len) {
    const uint8_t *p = (const uint8_t *)data;
    uint32_t h = 2166136261u;
    for (size_t i = 0; i < len; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

/* Tool 2: Bounded Fixed-Point (Q16.16) Parallel Worker Kernel */
static void *worker_lane_fn(void *arg) {
    WorkerArgs *wa = (WorkerArgs *)arg;
    SuperPcArena *arena = wa->arena;
    int64_t acc = (int64_t)(1u << 16) + (int64_t)(wa->lane_id * 256u);

    for (uint64_t e = 0; e < wa->epochs; e++) {
        if (atomic_load_explicit(&arena->stop_flag, memory_order_acquire)) {
            break;
        }
        uint64_t t0 = now_ns_monotonic();
        for (uint32_t k = 0; k < 64u; k++) {
            int64_t step_w = (int64_t)((1u << 16) + ((e + k + wa->lane_id) & 0x3Fu));
            acc = (acc * step_w) >> 16;
            if (acc > (1LL << 32)) {
                acc = (1LL << 16);
            }
        }
        uint64_t dt = now_ns_monotonic() - t0;
        uint32_t flags = 1u;
        if (wa->budget_ns > 0u && dt > wa->budget_ns) {
            flags |= (1u << 1);
            atomic_fetch_add_explicit(&arena->budget_breaches, 1u, memory_order_relaxed);
        }

        uint64_t seq = atomic_fetch_add_explicit(&arena->total_ticks, 1u, memory_order_acq_rel);
        PulseSlot *slot = &arena->pool[seq & (ARENA_SLOTS - 1u)];
        slot->tick = seq;
        slot->nsec_delta = dt;
        slot->q16_value = acc;
        slot->lane_id = wa->lane_id;
        slot->flags = flags;
        atomic_store_explicit(&slot->generation, seq + 1u, memory_order_release);

        if (!ring_push_slot(&arena->ring, slot)) {
            atomic_fetch_add_explicit(&arena->dropped_ticks, 1u, memory_order_relaxed);
        }
    }
    return NULL;
}

/* Tool 3: Page-Aligned Direct/Synced Journal Commit */
static int flush_arena_wal(const char *path, SuperPcArena *arena) {
    if (!path || !arena) return -1;
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return -1;

    memset(arena->io_buf, 0, sizeof(arena->io_buf));
    uint64_t ticks = atomic_load_explicit(&arena->total_ticks, memory_order_acquire);
    uint64_t breaches = atomic_load_explicit(&arena->budget_breaches, memory_order_acquire);

    struct __attribute__((packed)) {
        uint32_t magic;
        uint32_t crc32;
        uint64_t total_ticks;
        uint64_t budget_breaches;
        PulseSlot last_slot;
    } rec;

    memset(&rec, 0, sizeof(rec));
    rec.magic = WAL_MAGIC;
    rec.total_ticks = ticks;
    rec.budget_breaches = breaches;
    rec.last_slot = arena->pool[(ticks > 0u ? (ticks - 1u) : 0u) & (ARENA_SLOTS - 1u)];
    rec.crc32 = fnv1a_32(&rec.total_ticks, sizeof(rec) - offsetof(__typeof__(rec), total_ticks));

    memcpy(arena->io_buf, &rec, sizeof(rec));
    size_t off = 0u;
    while (off < sizeof(arena->io_buf)) {
        ssize_t w = write(fd, arena->io_buf + off, sizeof(arena->io_buf) - off);
        if (w < 0) {
            if (errno == EINTR) continue;
            close(fd);
            return -1;
        }
        off += (size_t)w;
    }
    while (fsync(fd) != 0) {
        if (errno != EINTR) {
            close(fd);
            return -1;
        }
    }
    close(fd);
    return 0;
}

int main(int argc, char **argv) {
    unsigned int lanes = 4u;
    uint64_t epochs = 64u;
    uint64_t budget_ns = 5000000ULL;
    const char *wal_path = "/tmp/superpc_audit/arena_pulse.wal";

    if (argc >= 2) lanes = (unsigned int)strtoul(argv[1], NULL, 10);
    if (argc >= 3) epochs = strtoull(argv[2], NULL, 10);
    if (argc >= 4) wal_path = argv[3];

    if (lanes == 0u || lanes > 64u) lanes = 4u;

    void *raw = NULL;
    if (posix_memalign(&raw, IO_ALIGN_SZ, sizeof(SuperPcArena)) != 0 || !raw) {
        fprintf(stderr, "arena alloc failed\n");
        return 1;
    }
    SuperPcArena *arena = (SuperPcArena *)raw;
    memset(arena, 0, sizeof(*arena));

    pthread_t *threads = calloc(lanes, sizeof(pthread_t));
    WorkerArgs *args = calloc(lanes, sizeof(WorkerArgs));
    if (!threads || !args) {
        free(threads);
        free(args);
        free(raw);
        return 1;
    }

    const uint64_t expected_total = (uint64_t)lanes * epochs;

    for (unsigned int i = 0; i < lanes; i++) {
        args[i] = (WorkerArgs){
            .arena = arena,
            .lane_id = i,
            .budget_ns = budget_ns,
            .epochs = epochs
        };
        if (pthread_create(&threads[i], NULL, worker_lane_fn, &args[i]) != 0) {
            atomic_store_explicit(&arena->stop_flag, true, memory_order_release);
            for (unsigned int j = 0; j < i; j++) pthread_join(threads[j], NULL);
            free(threads);
            free(args);
            free(raw);
            return 1;
        }
    }

    /* Drain concurrently while workers run until all ticks are accounted for */
    PulseSlot drained;
    uint64_t popped = 0u;
    for (;;) {
        RingPopStatus st = ring_pop_slot_status(&arena->ring, &drained);
        if (st == RING_POP_OK) {
            popped++;
            continue;
        }
        uint64_t dropped = atomic_load_explicit(&arena->dropped_ticks, memory_order_acquire);
        if (st == RING_POP_EMPTY && (popped + dropped) >= expected_total) {
            break;
        }
        sched_yield();
    }

    for (unsigned int i = 0; i < lanes; i++) {
        pthread_join(threads[i], NULL);
    }

    uint64_t total = atomic_load_explicit(&arena->total_ticks, memory_order_acquire);
    uint64_t dropped = atomic_load_explicit(&arena->dropped_ticks, memory_order_acquire);
    uint64_t breaches = atomic_load_explicit(&arena->budget_breaches, memory_order_acquire);
    int wal_rc = flush_arena_wal(wal_path, arena);

    printf("LANES=%u EPOCHS=%llu TOTAL_TICKS=%llu DRAINED=%llu DROPPED=%llu BREACHES=%llu WAL_RC=%d\n",
           lanes,
           (unsigned long long)epochs,
           (unsigned long long)total,
           (unsigned long long)popped,
           (unsigned long long)dropped,
           (unsigned long long)breaches,
           wal_rc);

    int ok = (wal_rc == 0) && (total == expected_total) && (total == (popped + dropped));
    free(threads);
    free(args);
    free(raw);
    return ok ? 0 : 1;
}

#endif /* BUILD_SHARED_LIB */
