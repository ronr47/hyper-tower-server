/* IPCPROOF - lock-free single-producer/single-consumer ring between two
 * processes over shared memory.
 *
 * The parent maps an anonymous MAP_SHARED region and forks. The child is the
 * producer, the parent the consumer. Each frame is FRAME_WORDS 64-bit words
 * written directly into the ring slot; the consumer checks every word in
 * place (no copy out) against the value the producer must have written for
 * that sequence number, so reordering, loss, duplication or a torn frame all
 * fail the run.
 *
 * Publication protocol: the producer fills a slot, then advances `head` with
 * release semantics; the consumer reads `head` with acquire, verifies, then
 * advances `tail` with release so the producer may reuse the slot. head and
 * tail live on separate cache lines.
 *
 * usage: ipcproof [FRAMES] [FRAME_WORDS]      default: 100000 64
 * exit:  0 verified, 1 verification or runtime failure, 2 bad arguments
 */
#define _GNU_SOURCE
#include <errno.h>
#include <inttypes.h>
#include <sched.h>
#include <stdalign.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { SLOTS = 1024, MAX_WORDS = 4096 }; /* SLOTS must be a power of two */

typedef struct {
    alignas(64) _Atomic uint64_t head; /* next sequence the producer will publish */
    alignas(64) _Atomic uint64_t tail; /* next sequence the consumer will verify */
    alignas(64) uint64_t words;
    alignas(64) uint64_t data[];      /* SLOTS * words */
} Ring;

static uint64_t expect(uint64_t seq, uint64_t w) {
    uint64_t x = seq * UINT64_C(0x9e3779b97f4a7c15) ^ (w + 1) * UINT64_C(0xc2b2ae3d27d4eb4f);
    x ^= x >> 31;
    return x;
}

static double now_s(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec * 1e-9;
}

static unsigned long long parse(const char *s, unsigned long long lo, unsigned long long hi, const char *what) {
    char *end;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (errno || !*s || *end || *s == '-' || v < lo || v > hi) {
        fprintf(stderr, "ipcproof: %s must be %llu..%llu\n", what, lo, hi);
        exit(2);
    }
    return v;
}

static void relax(unsigned *spins) {
    if (++*spins < 256)
        __builtin_ia32_pause();
    else {
        *spins = 0;
        sched_yield();
    }
}

int main(int argc, char **argv) {
    if (argc > 3) {
        fprintf(stderr, "usage: ipcproof [FRAMES] [FRAME_WORDS]\n");
        return 2;
    }
    uint64_t frames = argc > 1 ? parse(argv[1], 1, 1000000000ULL, "FRAMES") : 100000;
    uint64_t words = argc > 2 ? parse(argv[2], 1, MAX_WORDS, "FRAME_WORDS") : 64;

    size_t bytes = sizeof(Ring) + (size_t)SLOTS * words * sizeof(uint64_t);
    Ring *r = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (r == MAP_FAILED) {
        perror("ipcproof: mmap");
        return 1;
    }
    if (!atomic_is_lock_free(&r->head)) {
        fprintf(stderr, "ipcproof: 64-bit atomics are not lock-free here\n");
        return 1;
    }
    atomic_init(&r->head, 0);
    atomic_init(&r->tail, 0);
    r->words = words;

    double t0 = now_s();
    pid_t pid = fork();
    if (pid < 0) {
        perror("ipcproof: fork");
        return 1;
    }
    if (pid == 0) { /* producer */
        unsigned spins = 0;
        for (uint64_t seq = 0; seq < frames; ++seq) {
            while (seq - atomic_load_explicit(&r->tail, memory_order_acquire) >= SLOTS)
                relax(&spins);
            uint64_t *slot = &r->data[(seq & (SLOTS - 1)) * words];
            for (uint64_t w = 0; w < words; ++w)
                slot[w] = expect(seq, w);
            atomic_store_explicit(&r->head, seq + 1, memory_order_release);
        }
        _exit(0);
    }

    /* consumer */
    uint64_t bad = 0, first_bad = 0;
    unsigned spins = 0;
    for (uint64_t seq = 0; seq < frames; ++seq) {
        while (atomic_load_explicit(&r->head, memory_order_acquire) <= seq)
            relax(&spins);
        const uint64_t *slot = &r->data[(seq & (SLOTS - 1)) * words];
        for (uint64_t w = 0; w < words; ++w)
            if (slot[w] != expect(seq, w)) {
                if (!bad++)
                    first_bad = seq;
                break;
            }
        atomic_store_explicit(&r->tail, seq + 1, memory_order_release);
    }
    double dt = now_s() - t0;

    int status = 0;
    if (waitpid(pid, &status, 0) < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        fprintf(stderr, "ipcproof: producer did not exit cleanly\n");
        bad++;
    }
    double payload = (double)frames * (double)words * sizeof(uint64_t);
    printf("IPCPROOF frames=%" PRIu64 " frame_bytes=%" PRIu64 " slots=%d time=%.3fs "
           "rate=%.0f frames/s payload=%.2f GiB/s ",
           frames, words * 8, SLOTS, dt, (double)frames / dt, payload / dt / (double)(1u << 30));
    if (bad)
        printf("FAIL bad_frames=%" PRIu64 " first_bad_seq=%" PRIu64 "\n", bad, first_bad);
    else
        printf("FIFO VERIFIED\n");
    munmap(r, bytes);
    return bad ? 1 : 0;
}
