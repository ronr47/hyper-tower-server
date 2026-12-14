#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/io_uring.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define QUEUE_DEPTH 64
#define DMA_CHUNK_SIZE  (256 * 1024)
#define ALIGNMENT   4096

static inline uint64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC_RAW, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s <file_path> [max_mb]\n", argv[0]);
        return 1;
    }

    int fd = open(argv[1], O_RDONLY | O_DIRECT);
    if (fd < 0) {
        perror("open(O_DIRECT)");
        return 1;
    }

    struct stat st;
    if (fstat(fd, &st) < 0) {
        perror("fstat");
        close(fd);
        return 1;
    }

    uint64_t max_bytes = (argc >= 3) ? (strtoull(argv[2], NULL, 10) * 1024ULL * 1024ULL) : (uint64_t)st.st_size;
    if (max_bytes == 0) max_bytes = 1024ULL * 1024ULL * 1024ULL;

    struct io_uring_params params;
    memset(&params, 0, sizeof(params));
    int ring_fd = (int)syscall(__NR_io_uring_setup, QUEUE_DEPTH, &params);
    if (ring_fd < 0) {
        perror("io_uring_setup");
        close(fd);
        return 1;
    }

    size_t sq_ring_sz = params.sq_off.array + params.sq_entries * sizeof(unsigned);
    size_t cq_ring_sz = params.cq_off.cqes + params.cq_entries * sizeof(struct io_uring_cqe);
    if (params.features & IORING_FEAT_SINGLE_MMAP) {
        if (cq_ring_sz > sq_ring_sz) sq_ring_sz = cq_ring_sz;
        cq_ring_sz = sq_ring_sz;
    }

    uint8_t *sq_ptr = mmap(0, sq_ring_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_SQ_RING);
    uint8_t *cq_ptr = (params.features & IORING_FEAT_SINGLE_MMAP)
        ? sq_ptr
        : mmap(0, cq_ring_sz, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_CQ_RING);
    struct io_uring_sqe *sqes = mmap(0, params.sq_entries * sizeof(struct io_uring_sqe),
                                     PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, ring_fd, IORING_OFF_SQES);

    if (sq_ptr == MAP_FAILED || cq_ptr == MAP_FAILED || sqes == MAP_FAILED) {
        perror("mmap(io_uring)");
        return 1;
    }

    unsigned *sq_tail = (unsigned *)(sq_ptr + params.sq_off.tail);
    unsigned *sq_mask = (unsigned *)(sq_ptr + params.sq_off.ring_mask);
    unsigned *sq_array = (unsigned *)(sq_ptr + params.sq_off.array);

    unsigned *cq_head = (unsigned *)(cq_ptr + params.cq_off.head);
    unsigned *cq_tail = (unsigned *)(cq_ptr + params.cq_off.tail);
    unsigned *cq_mask = (unsigned *)(cq_ptr + params.cq_off.ring_mask);
    struct io_uring_cqe *cqes = (struct io_uring_cqe *)(cq_ptr + params.cq_off.cqes);

    void *buffers[QUEUE_DEPTH];
    uint64_t free_mask = ~0ULL; // Bitmask of available 256KB DMA slots
    for (int i = 0; i < QUEUE_DEPTH; i++) {
        if (posix_memalign(&buffers[i], ALIGNMENT, DMA_CHUNK_SIZE) != 0) {
            perror("posix_memalign");
            return 1;
        }
    }

    uint64_t offset = 0;
    uint64_t bytes_done = 0;
    uint64_t checksum = 0;
    unsigned in_flight = 0;
    uint64_t t0 = now_ns();

    while (bytes_done < max_bytes || in_flight > 0) {
        unsigned submitted = 0;
        while (free_mask != 0 && offset < max_bytes) {
            int slot = __builtin_ctzll(free_mask);
            free_mask &= ~(1ULL << slot);

            unsigned tail = *sq_tail;
            unsigned idx = tail & *sq_mask;
            struct io_uring_sqe *sqe = &sqes[idx];
            memset(sqe, 0, sizeof(*sqe));
            sqe->opcode = IORING_OP_READ;
            sqe->fd = fd;
            sqe->off = offset;
            sqe->addr = (uint64_t)(uintptr_t)buffers[slot];
            sqe->len = DMA_CHUNK_SIZE;
            sqe->user_data = (uint64_t)slot;

            sq_array[idx] = idx;
            __atomic_store_n(sq_tail, tail + 1, __ATOMIC_RELEASE);

            offset += DMA_CHUNK_SIZE;
            in_flight++;
            submitted++;
        }

        if (submitted > 0 || in_flight > 0) {
            if (syscall(__NR_io_uring_enter, ring_fd, submitted, 1, IORING_ENTER_GETEVENTS, NULL, 0) < 0) {
                perror("io_uring_enter");
                return 1;
            }
        }

        unsigned head = *cq_head;
        while (head != __atomic_load_n(cq_tail, __ATOMIC_ACQUIRE)) {
            struct io_uring_cqe *cqe = &cqes[head & *cq_mask];
            int slot = (int)cqe->user_data;
            free_mask |= (1ULL << slot);
            in_flight--;
            head++;

            if (cqe->res <= 0) {
                offset = max_bytes; // Stop further submissions on EOF
                continue;
            }
            uint64_t *words = (uint64_t *)buffers[slot];
            checksum ^= words[0] ^ words[(cqe->res / 8) - 1];
            bytes_done += (uint64_t)cqe->res;
        }
        __atomic_store_n(cq_head, head, __ATOMIC_RELEASE);
    }

    uint64_t dt = now_ns() - t0;
    double gb = (double)bytes_done / (1024.0 * 1024.0 * 1024.0);
    double gbps = gb / ((double)dt / 1e9);
    printf("[URING_DMA] Target: %s | O_DIRECT Page-Cache Bypass\n", argv[1]);
    printf("[URING_DMA] Read %.2f MB in %.2f ms -> %.2f GB/s Raw NVMe DMA (Sig: 0x%016lx)\n",
           (double)bytes_done / (1024.0 * 1024.0), dt / 1e6, gbps, checksum);

    for (int i = 0; i < QUEUE_DEPTH; i++) free(buffers[i]);
    close(ring_fd);
    close(fd);
    return 0;
}
