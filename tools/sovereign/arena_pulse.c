#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct {
    uint64_t seq;
    uint64_t elapsed_ns;
    uint64_t mem_total_kb;
    uint64_t mem_avail_kb;
    double   load_1m;
} PulseSample;

typedef struct {
    PulseSample *slots;
    size_t       capacity;
    _Atomic size_t head;
} ArenaRing;

static uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static void read_mem_proc(uint64_t *total_kb, uint64_t *avail_kb) {
    *total_kb = 0;
    *avail_kb = 0;
    FILE *fp = fopen("/proc/meminfo", "r");
    if (!fp) return;
    char line[256];
    while (fgets(line, sizeof(line), fp)) {
        unsigned long long val = 0;
        if (sscanf(line, "MemTotal: %llu kB", &val) == 1) {
            *total_kb = (uint64_t)val;
        } else if (sscanf(line, "MemAvailable: %llu kB", &val) == 1) {
            *avail_kb = (uint64_t)val;
        }
        if (*total_kb && *avail_kb) break;
    }
    fclose(fp);
}

static double read_load_1m(void) {
    FILE *fp = fopen("/proc/loadavg", "r");
    if (!fp) return 0.0;
    double l1 = 0.0;
    if (fscanf(fp, "%lf", &l1) != 1) l1 = 0.0;
    fclose(fp);
    return l1;
}

static void sleep_ns(uint64_t ns) {
    struct timespec req;
    req.tv_sec = (time_t)(ns / 1000000000ULL);
    req.tv_nsec = (long)(ns % 1000000000ULL);
    while (nanosleep(&req, &req) == -1 && errno == EINTR) {}
}

static double sample_used_pct(const PulseSample *s) {
    if (s->mem_total_kb == 0 || s->mem_avail_kb > s->mem_total_kb) {
        return 0.0;
    }
    return 100.0 * (double)(s->mem_total_kb - s->mem_avail_kb) / (double)s->mem_total_kb;
}

static double sample_used_mib(const PulseSample *s) {
    if (s->mem_total_kb == 0 || s->mem_avail_kb > s->mem_total_kb) {
        return 0.0;
    }
    return (double)(s->mem_total_kb - s->mem_avail_kb) / 1024.0;
}

static double sample_total_mib(const PulseSample *s) {
    return (double)s->mem_total_kb / 1024.0;
}

int main(int argc, char **argv) {
    size_t cap = 256;
    uint64_t interval_ms = 250;
    size_t iterations = 4;
    bool dump = false;
    bool csv = false;

    const char *pos[3] = {NULL, NULL, NULL};
    int pos_cnt = 0;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--dump") == 0) {
            dump = true;
        } else if (strcmp(argv[i], "--csv") == 0) {
            csv = true;
        } else if (pos_cnt < 3) {
            pos[pos_cnt++] = argv[i];
        }
    }

    if (pos[0]) {
        long v = strtol(pos[0], NULL, 10);
        if (v > 0 && v <= 1000000) cap = (size_t)v;
    }
    if (pos[1]) {
        long v = strtol(pos[1], NULL, 10);
        if (v >= 1 && v <= 60000) interval_ms = (uint64_t)v;
    }
    if (pos[2]) {
        long v = strtol(pos[2], NULL, 10);
        if (v > 0 && v <= 1000000) iterations = (size_t)v;
    }

    ArenaRing ring;
    ring.capacity = cap;
    ring.slots = (PulseSample *)calloc(cap, sizeof(PulseSample));
    if (!ring.slots) {
        perror("calloc");
        return 1;
    }
    atomic_init(&ring.head, 0);

    uint64_t t0 = now_ns();
    for (size_t i = 0; i < iterations; i++) {
        PulseSample s;
        s.seq = (uint64_t)i + 1;
        s.elapsed_ns = now_ns() - t0;
        read_mem_proc(&s.mem_total_kb, &s.mem_avail_kb);
        s.load_1m = read_load_1m();

        size_t idx = atomic_fetch_add_explicit(&ring.head, 1, memory_order_acq_rel) % ring.capacity;
        ring.slots[idx] = s;

        double used_pct = sample_used_pct(&s);
        unsigned long long used_mib = (s.mem_total_kb >= s.mem_avail_kb)
            ? (unsigned long long)((s.mem_total_kb - s.mem_avail_kb) / 1024ULL)
            : 0ULL;
        unsigned long long total_mib = (unsigned long long)(s.mem_total_kb / 1024ULL);

        if (!csv) {
            printf("PULSE #%llu | +%llums | MEM_USED=%.1f%% (%llu/%llu MiB) | LOAD_1M=%.2f\n",
                   (unsigned long long)s.seq,
                   (unsigned long long)(s.elapsed_ns / 1000000ULL),
                   used_pct,
                   used_mib,
                   total_mib,
                   s.load_1m);
        }

        if (i + 1 < iterations) {
            sleep_ns(interval_ms * 1000000ULL);
        }
    }

    size_t total_writes = atomic_load_explicit(&ring.head, memory_order_acquire);
    size_t stored = total_writes < ring.capacity ? total_writes : ring.capacity;
    size_t start_idx = total_writes > ring.capacity ? (total_writes % ring.capacity) : 0;

    if (stored > 0) {
        double min_pct = 100.0, max_pct = 0.0, sum_pct = 0.0;
        double min_mib = 0.0, max_mib = 0.0, sum_mib = 0.0;

        if (csv) {
            printf("seq,elapsed_ms,mem_used_pct,mem_used_mib,mem_total_mib,load_1m\n");
        }

        for (size_t k = 0; k < stored; k++) {
            size_t slot = (start_idx + k) % ring.capacity;
            const PulseSample *sp = &ring.slots[slot];
            double p = sample_used_pct(sp);
            double m = sample_used_mib(sp);
            double tot_m = sample_total_mib(sp);
            unsigned long long elapsed_ms = (unsigned long long)(sp->elapsed_ns / 1000000ULL);

            if (k == 0 || p < min_pct) min_pct = p;
            if (k == 0 || p > max_pct) max_pct = p;
            if (k == 0 || m < min_mib) min_mib = m;
            if (k == 0 || m > max_mib) max_mib = m;
            sum_pct += p;
            sum_mib += m;

            if (csv) {
                printf("%llu,%llu,%.2f,%.2f,%.2f,%.2f\n",
                       (unsigned long long)sp->seq,
                       elapsed_ms,
                       p,
                       m,
                       tot_m,
                       sp->load_1m);
            } else if (dump) {
                printf("DUMP #%llu | +%llums | MEM_USED=%.2f%% (%.1f MiB) | LOAD_1M=%.2f\n",
                       (unsigned long long)sp->seq,
                       elapsed_ms,
                       p,
                       m,
                       sp->load_1m);
            }
        }

        double avg_pct = sum_pct / (double)stored;
        double avg_mib = sum_mib / (double)stored;
        if (csv) {
            fprintf(stderr,
                    "RING_STATS // stored=%zu/%zu | MIN=%.1f%% (%.1f MiB) | MAX=%.1f%% (%.1f MiB) | AVG=%.1f%% (%.1f MiB)\n",
                    stored,
                    ring.capacity,
                    min_pct,
                    min_mib,
                    max_pct,
                    max_mib,
                    avg_pct,
                    avg_mib);
        } else {
            printf("RING_STATS // stored=%zu/%zu | MIN=%.1f%% (%.1f MiB) | MAX=%.1f%% (%.1f MiB) | AVG=%.1f%% (%.1f MiB)\n",
                   stored,
                   ring.capacity,
                   min_pct,
                   min_mib,
                   max_pct,
                   max_mib,
                   avg_pct,
                   avg_mib);
        }
    }

    free(ring.slots);
    return 0;
}
