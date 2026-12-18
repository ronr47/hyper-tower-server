#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define RING_MAGIC 0x534F5652494E4731ULL
#define SLOT_COUNT 65536ULL
#define SLOT_SIZE  256ULL

typedef struct {
    uint64_t magic;
    uint64_t slot_count;
    uint64_t slot_size;
    uint8_t  _pad0[40];

    _Alignas(64) _Atomic uint64_t write_idx;
    uint8_t  _pad1[56];

    _Alignas(64) _Atomic uint64_t read_idx;
    uint8_t  _pad2[56];

    _Alignas(64) _Atomic uint64_t dropped;
    uint8_t  _pad3[56];

    _Alignas(64) uint8_t slots[SLOT_COUNT * SLOT_SIZE];
} laminar_arena_t;

typedef struct {
    uint64_t tsc_ns;
    uint32_t len;
    uint32_t tag;
    uint8_t  payload[SLOT_SIZE - 16];
} laminar_frame_t;

static inline uint64_t mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

enum { ARENA_ATTACH, ARENA_INIT, ARENA_FRESH };

/* ARENA_ATTACH: the file must already be a ring of this geometry.
 * ARENA_INIT:   create the file, or reset an existing ring; any other file is
 *               refused rather than overwritten.
 * ARENA_FRESH:  the file must not exist yet (used by bench). */
static laminar_arena_t *arena_open(const char *path, int mode) {
    const size_t sz = sizeof(laminar_arena_t);
    int created = 0;
    int fd = -1;
    if (mode != ARENA_ATTACH) {
        fd = open(path, O_RDWR | O_CREAT | O_EXCL, 0600);
        if (fd >= 0) created = 1;
        else if (errno != EEXIST || mode == ARENA_FRESH) {
            fprintf(stderr, "%s: %s\n", path, errno == EEXIST ? "already exists" : strerror(errno));
            exit(1);
        }
    }
    if (fd < 0) fd = open(path, O_RDWR);
    if (fd < 0) { perror(path); exit(1); }

    struct stat st;
    if (fstat(fd, &st) < 0) { perror("fstat arena"); exit(1); }
    if (created) {
        if (ftruncate(fd, (off_t)sz) < 0) { perror("ftruncate"); unlink(path); exit(1); }
    } else if (!S_ISREG(st.st_mode) || (size_t)st.st_size != sz) {
        fprintf(stderr, "%s: not a laminar ring (size %lld, expected %zu)\n",
                path, (long long)st.st_size, sz);
        exit(1);
    }
    laminar_arena_t *a = (laminar_arena_t *)mmap(NULL, sz, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (a == MAP_FAILED) { perror("mmap arena"); exit(1); }
    close(fd);

    if (!created && (a->magic != RING_MAGIC || a->slot_count != SLOT_COUNT ||
                     a->slot_size != SLOT_SIZE)) {
        fprintf(stderr, "%s: not a laminar ring of this geometry; left untouched\n", path);
        exit(1);
    }
    if (created || mode == ARENA_INIT) {
        a->slot_count = SLOT_COUNT;
        a->slot_size = SLOT_SIZE;
        atomic_store_explicit(&a->write_idx, 0, memory_order_relaxed);
        atomic_store_explicit(&a->read_idx, 0, memory_order_relaxed);
        atomic_store_explicit(&a->dropped, 0, memory_order_relaxed);
        /* Magic last, so a reader never sees the magic with stale indices. */
        atomic_thread_fence(memory_order_release);
        a->magic = RING_MAGIC;
    }
    return a;
}

/* Returns 0 when the ring is full and leaves `dropped` alone: a producer that
 * retries has lost nothing. */
static inline int ring_try_push(laminar_arena_t *a, uint32_t tag, const void *data, uint32_t len) {
    uint64_t w = atomic_load_explicit(&a->write_idx, memory_order_relaxed);
    uint64_t r = atomic_load_explicit(&a->read_idx, memory_order_acquire);
    if (w - r >= SLOT_COUNT) return 0;
    laminar_frame_t *f = (laminar_frame_t *)(a->slots + ((w & (SLOT_COUNT - 1)) * SLOT_SIZE));
    if (len > sizeof(f->payload)) len = (uint32_t)sizeof(f->payload);
    f->tsc_ns = mono_ns();
    f->len = len;
    f->tag = tag;
    memcpy(f->payload, data, len);
    atomic_store_explicit(&a->write_idx, w + 1, memory_order_release);
    return 1;
}

/* Push or discard: a frame that does not fit is lost and counted in `dropped`. */
static inline int ring_push(laminar_arena_t *a, uint32_t tag, const void *data, uint32_t len) {
    if (ring_try_push(a, tag, data, len)) return 1;
    atomic_fetch_add_explicit(&a->dropped, 1, memory_order_relaxed);
    return 0;
}

static inline int ring_pop(laminar_arena_t *a, laminar_frame_t *out) {
    uint64_t r = atomic_load_explicit(&a->read_idx, memory_order_relaxed);
    uint64_t w = atomic_load_explicit(&a->write_idx, memory_order_acquire);
    if (r == w) return 0;
    const laminar_frame_t *f = (const laminar_frame_t *)(a->slots + ((r & (SLOT_COUNT - 1)) * SLOT_SIZE));
    *out = *f;
    atomic_store_explicit(&a->read_idx, r + 1, memory_order_release);
    return 1;
}

/* The ring has one producer and one consumer. Separate `pub` and `drain`
 * processes may run at once, so each CLI call holds an exclusive flock on the
 * ring file; without it two publishers can claim the same slot and lose a frame
 * without counting it. The in-process paths (bench) take no lock. */
static int lock_ring(const char *path) {
    int fd = open(path, O_RDONLY);
    if (fd < 0 || flock(fd, LOCK_EX) < 0) { perror(path); exit(1); }
    return fd;
}

static int run_bench(const char *path, uint64_t count) {
    laminar_arena_t *a = arena_open(path, ARENA_FRESH);
    pid_t pid = fork();
    if (pid < 0) { perror("fork"); unlink(path); return 1; }

    if (pid == 0) {
        laminar_frame_t frame;
        uint64_t got = 0;
        while (got < count) {
            if (ring_pop(a, &frame)) {
                got++;
            } else {
#if defined(__x86_64__)
                __builtin_ia32_pause();
#endif
            }
        }
        _exit(0);
    }

    const char msg[] = "logpoint:scope_var=0x7ffe9a20;state=RUNNING";
    uint32_t mlen = (uint32_t)sizeof(msg) - 1;
    uint64_t t0 = mono_ns();
    uint64_t sent = 0, full = 0;
    while (sent < count) {
        if (ring_try_push(a, 158U, msg, mlen)) {
            sent++;
        } else {
            full++;
#if defined(__x86_64__)
            __builtin_ia32_pause();
#endif
        }
    }
    int status = 0;
    if (waitpid(pid, &status, 0) < 0) { perror("waitpid"); unlink(path); return 1; }
    uint64_t dt = mono_ns() - t0;
    uint64_t received = atomic_load(&a->read_idx);
    unlink(path);
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0 || received != count) {
        fprintf(stderr, "consumer failed: received %llu of %llu frames\n",
                (unsigned long long)received, (unsigned long long)count);
        return 1;
    }
    double sec = (double)dt / 1e9;
    double mps = ((double)count / 1e6) / sec;
    double gbps = ((double)(count * SLOT_SIZE) / (1024.0 * 1024.0 * 1024.0)) / sec;

    printf("LAMINAR_RING : %llu frames | %.4f s | %.2f M frames/s | %.2f GiB/s of slots | "
           "received=%llu | full-ring retries=%llu\n",
           (unsigned long long)count, sec, mps, gbps,
           (unsigned long long)received, (unsigned long long)full);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr,
            "Usage:\n"
            "  %s init  <shm_path>\n"
            "  %s pub   <shm_path> <message>\n"
            "  %s drain <shm_path>\n"
            "  %s stat  <shm_path>\n"
            "  %s bench <new_shm_path> [frame_count]   (creates, then deletes, its own ring)\n",
            argv[0], argv[0], argv[0], argv[0], argv[0]);
        return 1;
    }
    const char *cmd = argv[1];
    const char *path = argv[2];

    if (strcmp(cmd, "init") == 0) {
        arena_open(path, ARENA_INIT);
        printf("Initialized arena: %s (%zu bytes)\n", path, sizeof(laminar_arena_t));
    } else if (strcmp(cmd, "pub") == 0) {
        if (argc < 4) { fprintf(stderr, "pub requires <message>\n"); return 1; }
        laminar_arena_t *a = arena_open(path, ARENA_ATTACH);
        int lk = lock_ring(path);
        int ok = ring_push(a, 1U, argv[3], (uint32_t)strlen(argv[3]));
        close(lk);
        if (!ok) {
            fprintf(stderr, "Ring full: frame dropped\n");
            return 2;
        }
    } else if (strcmp(cmd, "drain") == 0) {
        laminar_arena_t *a = arena_open(path, ARENA_ATTACH);
        int lk = lock_ring(path);
        laminar_frame_t f;
        while (ring_pop(a, &f)) {
            printf("[%llu ns | tag=%u] %.*s\n",
                   (unsigned long long)f.tsc_ns, f.tag, (int)f.len, (const char *)f.payload);
        }
        close(lk);
    } else if (strcmp(cmd, "stat") == 0) {
        laminar_arena_t *a = arena_open(path, ARENA_ATTACH);
        uint64_t w = atomic_load(&a->write_idx);
        uint64_t r = atomic_load(&a->read_idx);
        uint64_t d = atomic_load(&a->dropped);
        printf("DEPTH=%llu/%llu | WRITTEN=%llu | READ=%llu | DROPPED=%llu\n",
               (unsigned long long)(w - r), (unsigned long long)SLOT_COUNT,
               (unsigned long long)w, (unsigned long long)r, (unsigned long long)d);
    } else if (strcmp(cmd, "bench") == 0) {
        uint64_t n = 2000000ULL;
        if (argc >= 4) {
            char *end = NULL;
            errno = 0;
            n = strtoull(argv[3], &end, 10);
            if (errno || end == argv[3] || *end != '\0' || n == 0) {
                fprintf(stderr, "bench: frame_count must be a positive integer\n");
                return 1;
            }
        }
        return run_bench(path, n);
    } else {
        fprintf(stderr, "Unknown subcommand: %s\n", cmd);
        return 1;
    }
    return 0;
}
