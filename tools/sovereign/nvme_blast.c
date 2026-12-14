#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    const uint8_t *base;
    size_t start;
    size_t end;
    uint64_t hash;
    uint64_t zero_bytes;
} WorkerSlice;

static inline uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC_RAW, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static void *scan_slice(void *arg) {
    WorkerSlice *w = (WorkerSlice *)arg;
    const uint8_t *p = w->base + w->start;
    size_t len = w->end - w->start;
    uint64_t h = 14695981039346656037ULL;
    uint64_t zeros = 0;

    size_t i = 0;
    for (; i + 8 <= len; i += 8) {
        uint64_t word;
        __builtin_memcpy(&word, p + i, 8);
        h ^= word;
        h *= 1099511628211ULL;
        if (word == 0) zeros += 8;
    }
    for (; i < len; i++) {
        h ^= p[i];
        h *= 1099511628211ULL;
        if (p[i] == 0) zeros++;
    }
    w->hash = h;
    w->zero_bytes = zeros;
    return NULL;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s <file_path>\n", argv[0]);
        return 1;
    }

    int fd = open(argv[1], O_RDONLY);
    if (fd < 0) {
        perror("open");
        return 1;
    }

    struct stat st;
    if (fstat(fd, &st) < 0 || st.st_size == 0) {
        fprintf(stderr, "[!] Invalid or empty file.\n");
        close(fd);
        return 1;
    }

    size_t size = (size_t)st.st_size;
    uint64_t t0 = now_ns();
    uint8_t *data = mmap(NULL, size, PROT_READ, MAP_PRIVATE | MAP_POPULATE, fd, 0);
    close(fd);
    if (data == MAP_FAILED) {
        perror("mmap");
        return 1;
    }
    madvise(data, size, MADV_SEQUENTIAL | MADV_WILLNEED);

    long ncores = sysconf(_SC_NPROCESSORS_ONLN);
    if (ncores < 1) ncores = 1;
    if ((size_t)ncores > size) ncores = 1;

    pthread_t *threads = calloc((size_t)ncores, sizeof(pthread_t));
    WorkerSlice *slices = calloc((size_t)ncores, sizeof(WorkerSlice));
    size_t chunk = size / (size_t)ncores;

    for (long c = 0; c < ncores; c++) {
        slices[c].base = data;
        slices[c].start = (size_t)c * chunk;
        slices[c].end = (c == ncores - 1) ? size : ((size_t)(c + 1) * chunk);
        pthread_create(&threads[c], NULL, scan_slice, &slices[c]);
    }

    uint64_t final_hash = 0;
    uint64_t total_zeros = 0;
    for (long c = 0; c < ncores; c++) {
        pthread_join(threads[c], NULL);
        final_hash ^= (slices[c].hash + (uint64_t)c * 0x9e3779b97f4a7c15ULL);
        total_zeros += slices[c].zero_bytes;
    }

    uint64_t dt = now_ns() - t0;
    double gb = (double)size / (1024.0 * 1024.0 * 1024.0);
    double gbps = gb / ((double)dt / 1e9);

    printf("[NVME_BLAST] File: %s | Size: %.2f MB | Cores: %ld\n",
           argv[1], (double)size / (1024.0 * 1024.0), ncores);
    printf("[NVME_BLAST] Throughput: %.2f GB/s (%.2f ms) | Hash: 0x%016lx | Null-Density: %.1f%%\n",
           gbps, dt / 1e6, final_hash, (double)total_zeros * 100.0 / (double)size);

    munmap(data, size);
    free(threads);
    free(slices);
    return 0;
}
