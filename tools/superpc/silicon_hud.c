#define _POSIX_C_SOURCE 200809L
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define LINUM_TRUTH_OK 0x42

static ssize_t read_file_buf(const char *path, char *buf, size_t cap) {
    if (cap == 0) return -1;
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    ssize_t n = read(fd, buf, cap - 1);
    close(fd);
    if (n >= 0) buf[n] = '\0';
    return n;
}

static unsigned long parse_meminfo_kb(const char *buf, const char *key) {
    const char *p = strstr(buf, key);
    if (!p) return 0;
    unsigned long val = 0;
    sscanf(p + strlen(key), " %lu", &val);
    return val;
}

int main(void) {
    char mem[4096] = {0};
    char load[128] = {0};

    if (read_file_buf("/proc/meminfo", mem, sizeof(mem)) <= 0) return 1;
    if (read_file_buf("/proc/loadavg", load, sizeof(load)) <= 0) return 2;

    unsigned long mem_total_kb = parse_meminfo_kb(mem, "MemTotal:");
    unsigned long mem_avail_kb = parse_meminfo_kb(mem, "MemAvailable:");
    unsigned long swap_total_kb = parse_meminfo_kb(mem, "SwapTotal:");
    unsigned long swap_free_kb = parse_meminfo_kb(mem, "SwapFree:");
    double l1 = 0.0, l5 = 0.0, l15 = 0.0;
    sscanf(load, "%lf %lf %lf", &l1, &l5, &l15);

    printf("DELLAMARIE // SILICON HUD\n");
    printf("RAM_AVAIL_MIB : %lu / %lu MiB\n", mem_avail_kb / 1024UL, mem_total_kb / 1024UL);
    printf("SWAP_USED_MIB : %lu / %lu MiB\n",
           (swap_total_kb - swap_free_kb) / 1024UL, swap_total_kb / 1024UL);
    printf("LOAD_AVG      : %.2f  %.2f  %.2f\n", l1, l5, l15);
    return (mem_avail_kb > 0) ? LINUM_TRUTH_OK : 3;
}
