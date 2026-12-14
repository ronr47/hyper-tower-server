#define _POSIX_C_SOURCE 200809L
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define RING_SLOTS 4096u
#define RING_MASK  (RING_SLOTS - 1u)

typedef struct __attribute__((aligned(64))) {
    uint64_t ns_stamp;
    uint32_t code;
    uint32_t flags;
    char     payload[48];
} pulse_slot_t;

typedef struct {
    _Alignas(64) _Atomic uint64_t write_idx;
    _Alignas(64) _Atomic uint64_t read_idx;
    _Alignas(64) pulse_slot_t slots[RING_SLOTS];
} pulse_ring_t;

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static pulse_ring_t *map_ring(const char *name, int create) {
    int flags = create ? (O_CREAT | O_RDWR) : O_RDWR;
    int fd = shm_open(name, flags, 0600);
    if (fd < 0) {
        perror("shm_open");
        return NULL;
    }
    if (create && ftruncate(fd, (off_t)sizeof(pulse_ring_t)) != 0) {
        perror("ftruncate");
        close(fd);
        return NULL;
    }
    void *addr = mmap(NULL, sizeof(pulse_ring_t), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (addr == MAP_FAILED) {
        perror("mmap");
        return NULL;
    }
    return (pulse_ring_t *)addr;
}

static int push_event(pulse_ring_t *r, uint32_t code, const char *msg) {
    uint64_t w = atomic_load_explicit(&r->write_idx, memory_order_relaxed);
    uint64_t r_pos = atomic_load_explicit(&r->read_idx, memory_order_acquire);
    if (w - r_pos >= RING_SLOTS) {
        return -1; /* Ring full: drop rather than block */
    }
    pulse_slot_t *slot = &r->slots[w & RING_MASK];
    slot->ns_stamp = now_ns();
    slot->code = code;
    slot->flags = 1;
    memset(slot->payload, 0, sizeof(slot->payload));
    if (msg) {
        snprintf(slot->payload, sizeof(slot->payload), "%s", msg);
    }
    atomic_store_explicit(&r->write_idx, w + 1, memory_order_release);
    return 0;
}

static int pop_event(pulse_ring_t *r, pulse_slot_t *out) {
    uint64_t rp = atomic_load_explicit(&r->read_idx, memory_order_relaxed);
    uint64_t wp = atomic_load_explicit(&r->write_idx, memory_order_acquire);
    if (rp >= wp) {
        return 0;
    }
    *out = r->slots[rp & RING_MASK];
    atomic_store_explicit(&r->read_idx, rp + 1, memory_order_release);
    return 1;
}

int main(int argc, char **argv) {
    const char *name = "/sovereign_pulse_v1";
    if (argc < 2) {
        fprintf(stderr, "Usage: %s <init|push <code|hex> <msg>|drain|unlink>\n", argv[0]);
        return 2;
    }
    if (strcmp(argv[1], "unlink") == 0) {
        if (shm_unlink(name) != 0) {
            perror("shm_unlink");
            return 1;
        }
        return 0;
    }
    if (strcmp(argv[1], "init") == 0) {
        pulse_ring_t *r = map_ring(name, 1);
        if (!r) return 1;
        atomic_store_explicit(&r->write_idx, 0, memory_order_relaxed);
        atomic_store_explicit(&r->read_idx, 0, memory_order_relaxed);
        munmap(r, sizeof(pulse_ring_t));
        return 0;
    }
    if (strcmp(argv[1], "push") == 0 && argc >= 4) {
        pulse_ring_t *r = map_ring(name, 1);
        if (!r) return 1;
        uint32_t code = (uint32_t)strtoul(argv[2], NULL, 0);
        int rc = push_event(r, code, argv[3]);
        munmap(r, sizeof(pulse_ring_t));
        if (rc != 0) {
            fprintf(stderr, "RING_FULL\n");
            return 1;
        }
        return 0;
    }
    if (strcmp(argv[1], "drain") == 0) {
        pulse_ring_t *r = map_ring(name, 0);
        if (!r) return 1;
        pulse_slot_t ev;
        while (pop_event(r, &ev)) {
            printf("%llu 0x%x %s\n", (unsigned long long)ev.ns_stamp, ev.code, ev.payload);
        }
        munmap(r, sizeof(pulse_ring_t));
        return 0;
    }
    fprintf(stderr, "Invalid command\n");
    return 2;
}
