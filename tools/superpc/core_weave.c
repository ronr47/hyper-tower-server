#define _POSIX_C_SOURCE 200809L
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    uint64_t iterations;
    uint64_t seed;
    uint64_t result;
} Worker;

static void *work(void *arg) {
    Worker *w = arg;
    uint64_t x = w->seed | 1ULL;

    for (uint64_t i = 0; i < w->iterations; ++i) {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x *= 2685821657736338717ULL;
    }

    w->result = x;
    return NULL;
}

static double seconds(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

int main(int argc, char **argv) {
    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    if (cpus < 1) cpus = 1;

    unsigned max = (unsigned)cpus;
    if (max > 64) max = 64;

    uint64_t total = 20000000ULL;
    if (argc > 1) {
        char *end = NULL;
        unsigned long long v = strtoull(argv[1], &end, 10);
        if (!end || *end || v < 1000 || v > 1000000000ULL) {
            fprintf(stderr, "Usage: %s [iterations: 1000..1000000000]\n",
                    argv[0]);
            return 2;
        }
        total = (uint64_t)v;
    }

    printf("SUPERPC / CORE WEAVE\n");
    printf("online_cpus=%ld workload=%llu\n", cpus,
           (unsigned long long)total);

    double baseline = 0.0;

    for (unsigned n = 1; n <= max; n *= 2) {
        pthread_t threads[64];
        Worker workers[64];
        uint64_t each = total / n;
        uint64_t remainder = total % n;

        double start = seconds();
        unsigned created = 0;

        for (unsigned i = 0; i < n; ++i) {
            workers[i].iterations = each + (i < remainder);
            workers[i].seed = 0x9e3779b97f4a7c15ULL ^ (i + 1);
            workers[i].result = 0;

            if (pthread_create(&threads[i], NULL, work, &workers[i])) {
                fprintf(stderr, "pthread_create failed\n");
                return 1;
            }
            created++;
        }

        uint64_t checksum = 0;
        for (unsigned i = 0; i < created; ++i) {
            if (pthread_join(threads[i], NULL)) {
                fprintf(stderr, "pthread_join failed\n");
                return 1;
            }
            checksum ^= workers[i].result;
        }

        double elapsed = seconds() - start;
        if (n == 1) baseline = elapsed;

        printf("workers=%-3u time=%8.4f s speedup=%6.2fx checksum=%016llx\n",
               n, elapsed, baseline / elapsed,
               (unsigned long long)checksum);

        if (n > max / 2) break;
    }

    return 0;
}
