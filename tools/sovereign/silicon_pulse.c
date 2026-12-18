#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define MAX_CORES 256
#define RING_MAGIC 0x534F5652494E4731ULL

typedef struct {
    uint64_t total;
    uint64_t idle;
    uint64_t iowait;
} core_sample_t;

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
} arena_hdr_t;

static volatile sig_atomic_t keep_running = 1;
static void on_sigint(int sig) { (void)sig; keep_running = 0; }

static int read_cpu_samples(core_sample_t *out, int max_cores) {
    FILE *fp = fopen("/proc/stat", "r");
    if (!fp) return 0;
    char line[512];
    int count = 0;
    while (fgets(line, sizeof(line), fp)) {
        if (strncmp(line, "cpu", 3) != 0) break;
        if (line[3] == ' ') continue;
        if (count >= max_cores) break;
        unsigned int id = 0;
        unsigned long long u=0, n=0, s=0, idl=0, iow=0, irq=0, sirq=0, stl=0;
        if (sscanf(line, "cpu%u %llu %llu %llu %llu %llu %llu %llu %llu",
                   &id, &u, &n, &s, &idl, &iow, &irq, &sirq, &stl) >= 5) {
            out[count].total = u + n + s + idl + iow + irq + sirq + stl;
            out[count].idle = idl;
            out[count].iowait = iow;
            count++;
        }
    }
    fclose(fp);
    return count;
}

static void read_mem(uint64_t *total_kb, uint64_t *avail_kb, uint64_t *dirty_kb) {
    *total_kb = *avail_kb = *dirty_kb = 0;
    FILE *fp = fopen("/proc/meminfo", "r");
    if (!fp) return;
    char line[256];
    while (fgets(line, sizeof(line), fp)) {
        unsigned long long v = 0;
        if (sscanf(line, "MemTotal: %llu kB", &v) == 1) *total_kb = v;
        else if (sscanf(line, "MemAvailable: %llu kB", &v) == 1) *avail_kb = v;
        else if (sscanf(line, "Dirty: %llu kB", &v) == 1) *dirty_kb = v;
    }
    fclose(fp);
}

static void read_disk_sectors(uint64_t *r_sec, uint64_t *w_sec) {
    *r_sec = *w_sec = 0;
    FILE *fp = fopen("/proc/diskstats", "r");
    if (!fp) return;
    char line[512];
    while (fgets(line, sizeof(line), fp)) {
        unsigned int maj=0, min=0;
        char dev[64];
        unsigned long long rio=0, rmerg=0, rsec=0, rtime=0, wio=0, wmerg=0, wsec=0;
        if (sscanf(line, "%u %u %63s %llu %llu %llu %llu %llu %llu %llu",
                   &maj, &min, dev, &rio, &rmerg, &rsec, &rtime, &wio, &wmerg, &wsec) == 10) {
            if ((strncmp(dev, "nvme", 4) == 0 && strstr(dev, "p") == NULL) ||
                (strncmp(dev, "sd", 2) == 0 && dev[2] >= 'a' && dev[2] <= 'z' && dev[3] == '\0') ||
                (strncmp(dev, "vd", 2) == 0 && dev[3] == '\0')) {
                *r_sec += rsec;
                *w_sec += wsec;
            }
        }
    }
    fclose(fp);
}

static const char *glyph_for(double pct) {
    static const char *bars[9] = {" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"};
    int idx = (int)(pct / 12.5);
    if (idx < 0) idx = 0;
    if (idx > 8) idx = 8;
    return bars[idx];
}

int main(int argc, char **argv) {
    int once = 0;
    const char *arena_path = "/dev/shm/sovereign/bus.ring";
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--once") == 0) once = 1;
        else arena_path = argv[i];
    }

    signal(SIGINT, on_sigint);
    core_sample_t prev[MAX_CORES] = {0}, curr[MAX_CORES] = {0};
    uint64_t pr_sec = 0, pw_sec = 0, cr_sec = 0, cw_sec = 0;
    uint64_t p_ring_w = 0;

    int ncores = read_cpu_samples(prev, MAX_CORES);
    read_disk_sectors(&pr_sec, &pw_sec);

    arena_hdr_t *arena = NULL;
    int afd = open(arena_path, O_RDONLY);
    struct stat ast;
    /* Map only a file big enough to hold the header: touching a mapping past
     * the end of a shorter file raises SIGBUS. */
    if (afd >= 0 && (fstat(afd, &ast) < 0 || !S_ISREG(ast.st_mode) ||
                     (size_t)ast.st_size < sizeof(arena_hdr_t))) {
        close(afd);
        afd = -1;
    }
    if (afd >= 0) {
        void *m = mmap(NULL, sizeof(arena_hdr_t), PROT_READ, MAP_SHARED, afd, 0);
        if (m != MAP_FAILED) {
            arena = (arena_hdr_t *)m;
            if (arena->magic == RING_MAGIC) p_ring_w = atomic_load(&arena->write_idx);
        }
        close(afd);
    }

    const struct timespec nap = { .tv_sec = 0, .tv_nsec = 250000000L };

    while (keep_running) {
        nanosleep(&nap, NULL);
        ncores = read_cpu_samples(curr, MAX_CORES);
        read_disk_sectors(&cr_sec, &cw_sec);

        uint64_t mem_tot = 0, mem_avail = 0, mem_dirty = 0;
        read_mem(&mem_tot, &mem_avail, &mem_dirty);

        if (!once) printf("\033[H\033[2J");
        printf("SILICON PULSE // %d CORES // DT=250ms\n", ncores);
        printf("────────────────────────────────────────────────────────────────────────\n");

        double sum_busy = 0.0, max_iow = 0.0;
        printf("CORES [");
        for (int c = 0; c < ncores; c++) {
            uint64_t dtot = curr[c].total - prev[c].total;
            uint64_t didl = (curr[c].idle + curr[c].iowait) - (prev[c].idle + prev[c].iowait);
            uint64_t diow = curr[c].iowait - prev[c].iowait;
            double busy = dtot > 0 ? 100.0 * (double)(dtot - didl) / (double)dtot : 0.0;
            double iowp = dtot > 0 ? 100.0 * (double)diow / (double)dtot : 0.0;
            if (iowp > max_iow) max_iow = iowp;
            sum_busy += busy;
            printf("%s", glyph_for(busy));
            prev[c] = curr[c];
        }
        double avg_busy = ncores > 0 ? sum_busy / (double)ncores : 0.0;
        printf("] AVG %5.1f%% | MAX_IOWAIT %4.1f%%\n", avg_busy, max_iow);

        uint64_t used_kb = mem_tot > mem_avail ? (mem_tot - mem_avail) : 0;
        double used_gb = (double)used_kb / (1024.0 * 1024.0);
        double tot_gb  = (double)mem_tot / (1024.0 * 1024.0);
        double dirty_mb = (double)mem_dirty / 1024.0;

        double r_mbps = ((double)(cr_sec - pr_sec) * 512.0 / (1024.0 * 1024.0)) * 4.0;
        double w_mbps = ((double)(cw_sec - pw_sec) * 512.0 / (1024.0 * 1024.0)) * 4.0;
        pr_sec = cr_sec;
        pw_sec = cw_sec;

        printf("MEM   %6.2f / %6.2f GiB (Dirty: %6.1f MiB)\n", used_gb, tot_gb, dirty_mb);
        printf("NVMe  READ %8.2f MiB/s  | WRITE %8.2f MiB/s\n", r_mbps, w_mbps);

        if (arena && arena->magic == RING_MAGIC) {
            uint64_t w = atomic_load(&arena->write_idx);
            uint64_t r = atomic_load(&arena->read_idx);
            uint64_t d = atomic_load(&arena->dropped);
            double fps = (double)(w - p_ring_w) * 4.0;
            p_ring_w = w;
            printf("ARENA DEPTH %5llu/%llu | %9.0f frames/s | DROPPED %llu%s\n",
                   (unsigned long long)(w - r),
                   (unsigned long long)arena->slot_count,
                   fps,
                   (unsigned long long)d,
                   d > 0 ? "  [!! OVERFLOW VIOLATION !!]" : "");
        } else {
            printf("ARENA [unmounted: %s]\n", arena_path);
        }

        if (max_iow > 15.0) {
            printf("VIOLATION: IO_STALL > 15%% — inspect dirty page writeback or NVMe queue.\n");
        }
        fflush(stdout);
        if (once) break;
    }
    return 0;
}
