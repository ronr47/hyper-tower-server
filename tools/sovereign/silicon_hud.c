#define _GNU_SOURCE
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define MAX_CORES 256

typedef struct {
    uint64_t user, nice, sys, idle, iowait, irq, softirq, steal;
} CpuTick;

static int read_file_buf(const char *path, char *buf, size_t cap) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    ssize_t n = read(fd, buf, cap - 1);
    close(fd);
    if (n <= 0) return -1;
    buf[n] = '\0';
    return (int)n;
}

static int parse_cpu_ticks(CpuTick *ticks, int max_cores) {
    char buf[32768];
    if (read_file_buf("/proc/stat", buf, sizeof(buf)) < 0) return 0;

    int count = 0;
    char *line = strtok(buf, "\n");
    while (line && count < max_cores) {
        if (strncmp(line, "cpu", 3) == 0 && line[3] >= '0' && line[3] <= '9') {
            sscanf(line + 3, "%*d %lu %lu %lu %lu %lu %lu %lu %lu",
                   &ticks[count].user, &ticks[count].nice, &ticks[count].sys,
                   &ticks[count].idle, &ticks[count].iowait, &ticks[count].irq,
                   &ticks[count].softirq, &ticks[count].steal);
            count++;
        }
        line = strtok(NULL, "\n");
    }
    return count;
}

static void read_mem_gb(double *used_gb, double *total_gb) {
    char buf[8192];
    *used_gb = 0;
    *total_gb = 0;
    if (read_file_buf("/proc/meminfo", buf, sizeof(buf)) < 0) return;

    uint64_t total_kb = 0, avail_kb = 0;
    char *line = strtok(buf, "\n");
    while (line) {
        if (strncmp(line, "MemTotal:", 9) == 0) sscanf(line + 9, "%lu", &total_kb);
        else if (strncmp(line, "MemAvailable:", 13) == 0) sscanf(line + 13, "%lu", &avail_kb);
        line = strtok(NULL, "\n");
    }
    *total_gb = (double)total_kb / (1024.0 * 1024.0);
    *used_gb = (double)(total_kb - avail_kb) / (1024.0 * 1024.0);
}

int main(int argc, char **argv) {
    int iterations = (argc >= 2) ? atoi(argv[1]) : 5;
    const char *bars[] = {" ", "▂", "▃", "▄", "▅", "▆", "▇", "█"};

    CpuTick prev[MAX_CORES] = {0}, curr[MAX_CORES] = {0};
    int ncores = parse_cpu_ticks(prev, MAX_CORES);
    if (ncores <= 0) return 1;

    printf("\033[2J\033[H");
    for (int iter = 0; iter < iterations; iter++) {
        usleep(250000); // 250ms hardware sample window
        parse_cpu_ticks(curr, MAX_CORES);

        double used_gb, total_gb;
        read_mem_gb(&used_gb, &total_gb);

        printf("\033[H");
        printf("LINUM SOVEREIGN HUD // CORES: %d | RAM: %.1f / %.1f GB (%.0f%%)\n",
               ncores, used_gb, total_gb, (used_gb / total_gb) * 100.0);
        printf("────────────────────────────────────────────────────────────────\n");
        printf("CORE MAP : ");

        double total_util = 0.0;
        for (int i = 0; i < ncores; i++) {
            uint64_t prev_idle = prev[i].idle + prev[i].iowait;
            uint64_t curr_idle = curr[i].idle + curr[i].iowait;
            uint64_t prev_tot = prev_idle + prev[i].user + prev[i].nice + prev[i].sys + prev[i].irq + prev[i].softirq + prev[i].steal;
            uint64_t curr_tot = curr_idle + curr[i].user + curr[i].nice + curr[i].sys + curr[i].irq + curr[i].softirq + curr[i].steal;

            uint64_t dt = curr_tot - prev_tot;
            uint64_t didle = curr_idle - prev_idle;
            double util = (dt > 0) ? (double)(dt - didle) * 100.0 / (double)dt : 0.0;
            total_util += util;

            int idx = (int)(util / 12.6);
            if (idx < 0) idx = 0;
            if (idx > 7) idx = 7;
            printf("%s", bars[idx]);
            if ((i + 1) % 32 == 0 && i + 1 < ncores) printf("\n           ");
        }
        printf("\nAGGREGATE: %.1f%% Compute Load | Status: %s\n",
               total_util / ncores, (used_gb / total_gb > 0.92) ? "PRESSURE" : "OPTIMAL [0x42]");
        fflush(stdout);
        memcpy(prev, curr, sizeof(CpuTick) * (size_t)ncores);
    }
    return 0;
}
