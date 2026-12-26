#define _GNU_SOURCE
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define RING_SLOTS 1024u
#define SLOT_BYTES 64u

struct RingHdr {
    _Alignas(64) _Atomic uint64_t head;
    _Alignas(64) _Atomic uint64_t tail;
    uint8_t data[RING_SLOTS * SLOT_BYTES];
};

static inline uint64_t mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC_RAW, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static inline uint64_t mix64(uint64_t h, uint64_t v) {
    h ^= v + 0x9e3779b97f4a7c15ULL + (h << 6) + (h >> 2);
    h *= 0xbf58476d1ce4e5b9ULL;
    return h ^ (h >> 31);
}

int main(int argc, char** argv) {
    uint64_t frames = (argc > 1) ? strtoull(argv[1], NULL, 10) : 1000000ULL;
    int corrupt_test = (argc > 2 && strcmp(argv[2], "--corrupt-test") == 0);

    int fd = memfd_create("superpc_ring", 0);
    if (fd < 0) { perror("memfd_create"); return 1; }
    if (ftruncate(fd, (off_t)sizeof(struct RingHdr)) != 0) { perror("ftruncate"); close(fd); return 1; }
    struct RingHdr* ring = mmap(NULL, sizeof(struct RingHdr), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (ring == MAP_FAILED) { perror("mmap"); return 1; }
    atomic_init(&ring->head, 0);
    atomic_init(&ring->tail, 0);

    uint64_t expected_hash = 0xcbf29ce484222325ULL;
    for (uint64_t s = 0; s < frames; ++s) expected_hash = mix64(expected_hash, s);

    pid_t pid = fork();
    if (pid < 0) { perror("fork"); munmap(ring, sizeof(struct RingHdr)); return 1; }

    if (pid == 0) {
        uint64_t seq = 0, t0 = mono_ns();
        while (seq < frames) {
            uint64_t h = atomic_load_explicit(&ring->head, memory_order_relaxed);
            uint64_t t = atomic_load_explicit(&ring->tail, memory_order_acquire);
            if (h - t < RING_SLOTS) {
                uint8_t* slot = ring->data + ((h & (RING_SLOTS - 1u)) * SLOT_BYTES);
                uint64_t val = seq;
                if (corrupt_test && seq == frames / 2) val ^= 1ULL;
                memcpy(slot, &val, sizeof(val));
                atomic_store_explicit(&ring->head, h + 1u, memory_order_release);
                seq++;
            }
        }
        double sec = (double)(mono_ns() - t0) / 1e9;
        printf("RING_PUMP role=producer frames=%llu elapsed_s=%.4f mfps=%.2f\n",
               (unsigned long long)frames, sec, (sec > 0.0) ? ((double)frames / sec) / 1e6 : 0.0);
        _exit(0);
    }

    uint64_t expected = 0, hash = 0xcbf29ce484222325ULL;
    while (expected < frames) {
        uint64_t h = atomic_load_explicit(&ring->head, memory_order_acquire);
        uint64_t t = atomic_load_explicit(&ring->tail, memory_order_relaxed);
        if (t < h) {
            uint8_t* slot = ring->data + ((t & (RING_SLOTS - 1u)) * SLOT_BYTES);
            uint64_t val = 0;
            memcpy(&val, slot, sizeof(val));
            hash = mix64(hash, val);
            atomic_store_explicit(&ring->tail, t + 1u, memory_order_release);
            expected++;
        }
    }

    int status = 0;
    waitpid(pid, &status, 0);
    int match = (hash == expected_hash);
    printf("RING_PUMP role=consumer verified=%llu checksum=0x%llx match=%d\n",
           (unsigned long long)expected, (unsigned long long)hash, match);
    munmap(ring, sizeof(struct RingHdr));
    return (WIFEXITED(status) && WEXITSTATUS(status) == 0 && match) ? 0 : 1;
}
