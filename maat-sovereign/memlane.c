/* MEMLANE - CPU-local memory copy lanes.
 *
 * One worker thread per permitted logical CPU (or the first N of them).
 * Each worker pins itself before touching memory, so its buffers are
 * first-touch allocated from the pinned CPU's side of the machine. It then
 * copies src -> dst for R rounds and verifies every word of the result.
 *
 * Reported figure: bytes copied per second, summed over lanes. Each copied
 * byte is read once and written once, so DRAM traffic is roughly twice this
 * figure. Buffers that fit in cache measure cache, not DRAM.
 *
 * usage: memlane [LANES] [MIB_PER_LANE] [ROUNDS]
 * exit:  0 verified, 1 verification or runtime failure, 2 bad arguments
 */
#define _GNU_SOURCE
#include <errno.h>
#include <inttypes.h>
#include <pthread.h>
#include <sched.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { ALIGN = 4096 };

typedef struct {
    int cpu;
    size_t bytes;
    unsigned rounds;
    pthread_barrier_t *start;
    double seconds;
    double t_start, t_end; /* absolute, CLOCK_MONOTONIC */
    int ok;
    int err;
} Lane;

static double now_s(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec * 1e-9;
}

static unsigned long parse_ul(const char *s, unsigned long lo, unsigned long hi, const char *what) {
    char *end;
    errno = 0;
    unsigned long v = strtoul(s, &end, 10);
    if (errno || !*s || *end || *s == '-' || v < lo || v > hi) {
        fprintf(stderr, "memlane: %s must be %lu..%lu\n", what, lo, hi);
        exit(2);
    }
    return v;
}

static uint64_t pattern(int cpu, size_t i, unsigned round) {
    /* Distinct per lane, word and round, so a stale or misplaced word fails. */
    uint64_t x = ((uint64_t)(unsigned)cpu << 48) ^ ((uint64_t)round << 40) ^ (uint64_t)i;
    x ^= x >> 33;
    x *= UINT64_C(0xff51afd7ed558ccd);
    x ^= x >> 33;
    return x;
}

static void *lane_main(void *arg) {
    Lane *l = arg;
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(l->cpu, &set);
    if ((l->err = pthread_setaffinity_np(pthread_self(), sizeof set, &set)) != 0) {
        pthread_barrier_wait(l->start);
        return NULL;
    }
    uint64_t *src = NULL, *dst = NULL;
    if ((l->err = posix_memalign((void **)&src, ALIGN, l->bytes)) != 0 ||
        (l->err = posix_memalign((void **)&dst, ALIGN, l->bytes)) != 0) {
        free(src);
        pthread_barrier_wait(l->start);
        return NULL;
    }
    size_t words = l->bytes / sizeof(uint64_t);
    /* First touch happens here, after pinning. */
    memset(dst, 0, l->bytes);
    for (size_t i = 0; i < words; ++i)
        src[i] = pattern(l->cpu, i, 0);

    pthread_barrier_wait(l->start);
    double t0 = now_s();
    l->t_start = t0;
    for (unsigned r = 0; r < l->rounds; ++r) {
        memcpy(dst, src, l->bytes);
        /* Make each round's source differ in one word so the compiler and
         * CPU cannot treat repeated copies as redundant. */
        src[r % words] = pattern(l->cpu, r % words, r + 1);
        __asm__ __volatile__("" ::: "memory");
    }
    l->t_end = now_s();
    l->seconds = l->t_end - t0;

    /* dst holds the last round's copy: src as it was before the final
     * one-word update. Rebuild that expectation and check every word. */
    unsigned last = l->rounds - 1;
    l->ok = 1;
    for (size_t i = 0; i < words && l->ok; ++i) {
        uint64_t want = pattern(l->cpu, i, 0);
        /* Rounds r < last with r % words == i updated word i; the latest
         * of them is r = i + words * floor((last - 1 - i) / words). */
        if (last > 0 && i <= (size_t)(last - 1)) {
            size_t r = i + words * (((size_t)last - 1 - i) / words);
            want = pattern(l->cpu, i, (unsigned)r + 1);
        }
        if (dst[i] != want)
            l->ok = 0;
    }
    free(src);
    free(dst);
    return NULL;
}

int main(int argc, char **argv) {
    cpu_set_t allowed;
    if (sched_getaffinity(0, sizeof allowed, &allowed) != 0) {
        perror("memlane: sched_getaffinity");
        return 1;
    }
    int cpus[CPU_SETSIZE];
    int ncpu = 0;
    for (int c = 0; c < CPU_SETSIZE; ++c)
        if (CPU_ISSET(c, &allowed))
            cpus[ncpu++] = c;

    unsigned long lanes = argc > 1 ? parse_ul(argv[1], 1, (unsigned long)ncpu, "LANES") : (unsigned long)ncpu;
    unsigned long mib = argc > 2 ? parse_ul(argv[2], 1, 4096, "MIB_PER_LANE") : 64;
    unsigned long rounds = argc > 3 ? parse_ul(argv[3], 1, 100000, "ROUNDS") : 20;
    if (argc > 4) {
        fprintf(stderr, "usage: memlane [LANES] [MIB_PER_LANE] [ROUNDS]\n");
        return 2;
    }

    Lane *ls = calloc(lanes, sizeof *ls);
    pthread_t *th = calloc(lanes, sizeof *th);
    pthread_barrier_t start;
    if (!ls || !th || pthread_barrier_init(&start, NULL, (unsigned)lanes + 1) != 0) {
        fprintf(stderr, "memlane: setup failed\n");
        return 1;
    }
    for (unsigned long i = 0; i < lanes; ++i) {
        ls[i] = (Lane){ .cpu = cpus[i], .bytes = mib << 20, .rounds = (unsigned)rounds, .start = &start };
        int e = pthread_create(&th[i], NULL, lane_main, &ls[i]);
        if (e) {
            fprintf(stderr, "memlane: pthread_create: %s\n", strerror(e));
            return 1;
        }
    }
    pthread_barrier_wait(&start);
    int fail = 0;
    double total_bytes = 0, first = 0, last_end = 0;
    int any = 0;
    for (unsigned long i = 0; i < lanes; ++i) {
        pthread_join(th[i], NULL);
        Lane *l = &ls[i];
        if (l->err) {
            printf("lane cpu=%d ERROR %s\n", l->cpu, strerror(l->err));
            fail = 1;
            continue;
        }
        double gib_s = (double)l->bytes * l->rounds / l->seconds / (double)(1u << 30);
        total_bytes += (double)l->bytes * l->rounds;
        if (!any || l->t_start < first)
            first = l->t_start;
        if (!any || l->t_end > last_end)
            last_end = l->t_end;
        any = 1;
        printf("lane cpu=%d copied=%lu MiB x %lu in %.3f s  %.2f GiB/s  payload=%s\n",
               l->cpu, mib, rounds, l->seconds, gib_s, l->ok ? "VERIFIED" : "MISMATCH");
        if (!l->ok)
            fail = 1;
    }
    /* Aggregate over the wall-clock span in which any lane was copying, so
     * lanes that finish early do not inflate the total. */
    double span = any ? last_end - first : 0;
    double agg = span > 0 ? total_bytes / span / (double)(1u << 30) : 0;
    printf("MEMLANE lanes=%lu buffer=%lu MiB rounds=%lu span=%.3f s copy_rate=%.2f GiB/s (aggregate; DRAM traffic ~2x) %s\n",
           lanes, mib, rounds, span, agg, fail ? "FAIL" : "VERIFIED");
    pthread_barrier_destroy(&start);
    free(ls);
    free(th);
    return fail;
}
