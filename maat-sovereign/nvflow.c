/* NVFLOW - observed NVMe namespace flow from block-layer counters.
 *
 * Samples /sys/block/<dev>/stat twice, INTERVAL seconds apart, and reports
 * what the device actually did in that window: read/write throughput, IOPS,
 * busy time and average queue depth. It never opens the device and never
 * issues I/O, so it measures the workload already running, not the device's
 * capability. An idle disk correctly reports near zero.
 *
 * Field meanings follow Documentation/admin-guide/iostats.rst (sectors are
 * always 512 bytes in this file, regardless of the device's block size).
 *
 * usage: nvflow [INTERVAL_SECONDS] [DEVICE]     default: 1, every nvme*n*
 * exit:  0 measured, 1 no device or read failure, 2 bad arguments
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { MAXDEV = 32 };

typedef struct {
    uint64_t rd_ios, rd_sec, rd_ticks, wr_ios, wr_sec, wr_ticks, in_flight, io_ticks, queue_ticks;
} Stat;

static int read_stat(const char *dev, Stat *s) {
    char path[96];
    /* Device names are bounded to 63 chars where they are collected. */
    snprintf(path, sizeof path, "/sys/block/%.63s/stat", dev);
    FILE *f = fopen(path, "r");
    if (!f)
        return -1;
    uint64_t rd_merges, wr_merges;
    int n = fscanf(f, "%" SCNu64 " %" SCNu64 " %" SCNu64 " %" SCNu64 " %" SCNu64 " %" SCNu64
                      " %" SCNu64 " %" SCNu64 " %" SCNu64 " %" SCNu64 " %" SCNu64,
                   &s->rd_ios, &rd_merges, &s->rd_sec, &s->rd_ticks, &s->wr_ios, &wr_merges,
                   &s->wr_sec, &s->wr_ticks, &s->in_flight, &s->io_ticks, &s->queue_ticks);
    fclose(f);
    return n == 11 ? 0 : -1;
}

static int is_namespace(const char *name) {
    /* nvme<ctrl>n<ns>, excluding partitions (nvme0n1p1) */
    unsigned c, ns;
    char tail;
    return sscanf(name, "nvme%un%u%c", &c, &ns, &tail) == 2;
}

static double now_s(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec * 1e-9;
}

int main(int argc, char **argv) {
    double interval = 1.0;
    if (argc > 1) {
        char *end;
        errno = 0;
        interval = strtod(argv[1], &end);
        if (errno || *end || !isfinite(interval) || interval < 0.1 || interval > 3600) {
            fprintf(stderr, "nvflow: INTERVAL must be 0.1..3600 seconds\n");
            return 2;
        }
    }
    if (argc > 3) {
        fprintf(stderr, "usage: nvflow [INTERVAL_SECONDS] [DEVICE]\n");
        return 2;
    }

    char devs[MAXDEV][64];
    int ndev = 0;
    if (argc > 2) {
        if (strchr(argv[2], '/') || strlen(argv[2]) >= sizeof devs[0]) {
            fprintf(stderr, "nvflow: DEVICE is a name such as nvme0n1\n");
            return 2;
        }
        snprintf(devs[ndev++], sizeof devs[0], "%s", argv[2]);
    } else {
        DIR *d = opendir("/sys/block");
        if (!d) {
            perror("nvflow: /sys/block");
            return 1;
        }
        struct dirent *e;
        while ((e = readdir(d)) && ndev < MAXDEV)
            if (is_namespace(e->d_name) && strlen(e->d_name) < sizeof devs[0])
                snprintf(devs[ndev++], sizeof devs[0], "%s", e->d_name);
        closedir(d);
    }
    if (ndev == 0) {
        printf("NVFLOW UNAVAILABLE no NVMe namespace under /sys/block\n");
        return 1;
    }

    Stat a[MAXDEV], b[MAXDEV];
    for (int i = 0; i < ndev; ++i)
        if (read_stat(devs[i], &a[i]) != 0) {
            printf("NVFLOW UNAVAILABLE %s: cannot read counters\n", devs[i]);
            return 1;
        }
    double t0 = now_s();
    struct timespec req = { (time_t)interval, (long)((interval - (double)(time_t)interval) * 1e9) };
    while (nanosleep(&req, &req) != 0 && errno == EINTR) {
    }
    double dt = now_s() - t0;

    int rc = 0;
    for (int i = 0; i < ndev; ++i) {
        if (read_stat(devs[i], &b[i]) != 0) {
            printf("NVFLOW UNAVAILABLE %s: counters vanished\n", devs[i]);
            rc = 1;
            continue;
        }
        double ms = dt * 1000.0;
        double rd_mib = (double)(b[i].rd_sec - a[i].rd_sec) * 512.0 / 1048576.0 / dt;
        double wr_mib = (double)(b[i].wr_sec - a[i].wr_sec) * 512.0 / 1048576.0 / dt;
        double rd_iops = (double)(b[i].rd_ios - a[i].rd_ios) / dt;
        double wr_iops = (double)(b[i].wr_ios - a[i].wr_ios) / dt;
        double busy = 100.0 * (double)(b[i].io_ticks - a[i].io_ticks) / ms;
        double qd = (double)(b[i].queue_ticks - a[i].queue_ticks) / ms;
        if (busy > 100.0)
            busy = 100.0;
        printf("NVFLOW %s window=%.2fs read=%.2f MiB/s write=%.2f MiB/s "
               "read_iops=%.0f write_iops=%.0f busy=%.1f%% avg_queue=%.2f in_flight=%" PRIu64 "\n",
               devs[i], dt, rd_mib, wr_mib, rd_iops, wr_iops, busy, qd, b[i].in_flight);
    }
    return rc;
}
