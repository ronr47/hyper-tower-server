#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include <x86intrin.h>

#define SHM_PATH "/dev/shm/linum_sovereign_ring"
#define SHM_TMP  "/dev/shm/linum_sovereign_ring.tmp"
#define RING_CAPACITY 65536
#define RING_MASK (RING_CAPACITY - 1)
#define CACHE_LINE 64
#define ARENA_MAGIC 0x4C494E554D52494EULL

typedef struct {
    uint64_t seq;
    uint64_t rdtsc_val;
    uint64_t payload[6];
} __attribute__((aligned(CACHE_LINE))) RingSlot;

typedef struct {
    _Atomic uint64_t magic;
    char pad_m[CACHE_LINE - sizeof(_Atomic uint64_t)];
    _Atomic uint64_t head;
    char pad0[CACHE_LINE - sizeof(_Atomic uint64_t)];
    _Atomic uint64_t tail;
    char pad1[CACHE_LINE - sizeof(_Atomic uint64_t)];
    RingSlot slots[RING_CAPACITY];
} SovereignArena;

static inline uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC_RAW, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static void pin_to_core(int core_id) {
    if (core_id < 0) return;
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(core_id, &set);
    if (sched_setaffinity(0, sizeof(set), &set) < 0) {
        perror("sched_setaffinity");
    }
}

static SovereignArena *map_arena(int create) {
    int fd = -1;
    if (create) {
        unlink(SHM_PATH);
        unlink(SHM_TMP);
        fd = open(SHM_TMP, O_RDWR | O_CREAT | O_EXCL, 0600);
        if (fd < 0) { perror("open(tmp)"); exit(1); }
        if (ftruncate(fd, sizeof(SovereignArena)) < 0) { perror("ftruncate"); exit(1); }
    } else {
        while ((fd = open(SHM_PATH, O_RDWR, 0600)) < 0) {
            if (errno != ENOENT) { perror("open(attach)"); exit(1); }
            _mm_pause();
        }
    }

    void *ptr = mmap(NULL, sizeof(SovereignArena), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (ptr == MAP_FAILED) { perror("mmap"); exit(1); }

    SovereignArena *arena = (SovereignArena *)ptr;
    if (create) {
        atomic_store_explicit(&arena->head, 0, memory_order_relaxed);
        atomic_store_explicit(&arena->tail, 0, memory_order_relaxed);
        atomic_store_explicit(&arena->magic, ARENA_MAGIC, memory_order_release);
        if (rename(SHM_TMP, SHM_PATH) < 0) { perror("rename"); exit(1); }
    }
    return arena;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s [--produce <count> [core] | --consume <count> [core] | --unlink]\n", argv[0]);
        return 1;
    }

    if (strcmp(argv[1], "--unlink") == 0) {
        unlink(SHM_PATH);
        unlink(SHM_TMP);
        return 0;
    }

    uint64_t count = (argc >= 3) ? strtoull(argv[2], NULL, 10) : 10000000ULL;
    int core = (argc >= 4) ? atoi(argv[3]) : -1;
    pin_to_core(core);

    if (strcmp(argv[1], "--produce") == 0) {
        SovereignArena *arena = map_arena(1);
        uint64_t cached_tail = 0;
        uint64_t t0 = now_ns();

        for (uint64_t i = 0; i < count; i++) {
            while (i - cached_tail >= RING_CAPACITY) {
                cached_tail = atomic_load_explicit(&arena->tail, memory_order_acquire);
                if (i - cached_tail >= RING_CAPACITY) _mm_pause();
            }
            RingSlot *slot = &arena->slots[i & RING_MASK];
            slot->seq = i;
            slot->rdtsc_val = (i & 63) == 0 ? __rdtsc() : 0;
            slot->payload[0] = i ^ 0xDEADBEEFCAFEBABEULL;
            if ((i & 31) == 31 || i == count - 1) {
                atomic_store_explicit(&arena->head, i + 1, memory_order_release);
            }
        }
        uint64_t dt = now_ns() - t0;
        double mops = (double)count / ((double)dt / 1e9) / 1e6;
        printf("[PRODUCER|C%d] Pushed %lu frames in %.3f ms -> %.2f M msgs/sec (%.2f GB/s)\n",
               core, count, dt / 1e6, mops, (mops * 64.0) / 1000.0);
        return 0;
    }

    if (strcmp(argv[1], "--consume") == 0) {
        SovereignArena *arena = map_arena(0);
        while (atomic_load_explicit(&arena->magic, memory_order_acquire) != ARENA_MAGIC) {
            _mm_pause();
        }

        uint64_t cached_head = 0;
        uint64_t total_cycles = 0;
        uint64_t samples = 0;
        uint64_t t0 = now_ns();

        for (uint64_t i = 0; i < count; i++) {
            while (cached_head == i) {
                cached_head = atomic_load_explicit(&arena->head, memory_order_acquire);
                if (cached_head == i) _mm_pause();
            }
            RingSlot *slot = &arena->slots[i & RING_MASK];
            if (slot->seq != i) {
                fprintf(stderr, "[!] SEQUENCE VIOLATION at %lu (got %lu)\n", i, slot->seq);
                exit(1);
            }
            if ((i & 63) == 0 && slot->rdtsc_val != 0) {
                total_cycles += (__rdtsc() - slot->rdtsc_val);
                samples++;
            }
            if ((i & 31) == 31 || i == count - 1) {
                atomic_store_explicit(&arena->tail, i + 1, memory_order_release);
            }
        }
        uint64_t dt = now_ns() - t0;
        double mops = (double)count / ((double)dt / 1e9) / 1e6;
        printf("[CONSUMER|C%d] Drained %lu frames in %.3f ms -> %.2f M msgs/sec | Avg Fabric Latency: %lu cycles\n",
               core, count, dt / 1e6, mops, samples ? (total_cycles / samples) : 0);
        return 0;
    }

    return 1;
}
