#define _POSIX_C_SOURCE 200809L
#include <fcntl.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#define LINUM_TRUTH_OK 0x42
#define SLOT_SIZE      64U

int main(int argc, char **argv) {
    const char *path = (argc > 1) ? argv[1] : "/dev/shm/aletheia_ring_frames";
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        perror("open");
        return 1;
    }

    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size < (off_t)SLOT_SIZE) {
        perror("fstat");
        close(fd);
        return 2;
    }

    size_t map_len = (size_t)st.st_size;
    const uint8_t *base = mmap(NULL, map_len, PROT_READ, MAP_SHARED, fd, 0);
    if (base == MAP_FAILED) {
        perror("mmap");
        close(fd);
        return 3;
    }

    size_t total_slots = map_len / SLOT_SIZE;
    size_t active_slots = 0;
    uint64_t max_seq = 0;
    uint32_t latest_mask = 0;
    uint32_t latest_max_rtt = 0;

    for (size_t i = 0; i < total_slots; ++i) {
        const uint8_t *s = base + (i * SLOT_SIZE);
        uint64_t seq = 0;
        uint32_t mask = 0;
        uint32_t max_rtt = 0;
        for (int b = 0; b < 8; ++b) seq |= ((uint64_t)s[4 + b]) << (8 * b);
        for (int b = 0; b < 4; ++b) mask |= ((uint32_t)s[20 + b]) << (8 * b);
        for (int b = 0; b < 4; ++b) max_rtt |= ((uint32_t)s[24 + b]) << (8 * b);
        if (seq != 0) {
            active_slots++;
            if (seq >= max_seq) {
                max_seq = seq;
                latest_mask = mask;
                latest_max_rtt = max_rtt;
            }
        }
    }

    munmap((void *)base, map_len);
    close(fd);

    printf("RING=%s BYTES=%zu SLOTS=%zu ACTIVE=%zu MAX_SEQ=%" PRIu64
           " MASK=0x%x MAX_RTT_MS=%u\n",
           path, map_len, total_slots, active_slots, max_seq, latest_mask, latest_max_rtt);
    return (active_slots > 0) ? LINUM_TRUTH_OK : 4;
}
