/* storage_and_elf.h — public interface of storage_and_elf.c */
#ifndef MAAT_STORAGE_AND_ELF_H
#define MAAT_STORAGE_AND_ELF_H

#include "hw_spec.h"

typedef enum {
    STATUS_OK = 0,
    STATUS_ERR_ARG = -1,
    STATUS_ERR_ALIGN = -2,
    STATUS_ERR_OVERFLOW = -3,
    STATUS_ERR_HW_TIMEOUT = -4,
    STATUS_ERR_HW_FAULT = -5,
    STATUS_ERR_CORRUPT = -6,
    STATUS_ERR_NOMEM = -7,
    STATUS_ERR_MAP = -8,
    STATUS_ERR_PERM = -9
} StatusCode;

/* ---- Bump arena (single-threaded) ---- */
void *arena_alloc_aligned(size_t size, size_t align);
void arena_reset(void);
size_t arena_mark(void);
void arena_release(size_t mark);
size_t arena_used(void);

/* ---- SSE self-test: double-precision math compiled to SSE2 ---- */
bool sse_selftest(void);

/* ---- xoshiro256** PRNG ---- */
typedef struct {
    uint64_t s[4];
} Xoshiro256State;

uint64_t xoshiro256_next(Xoshiro256State *st);

/* ---- Q16.16 dot product with cycle budget ----
 * Returns STATUS_ERR_OVERFLOW if the accumulator would overflow int64_t. */
StatusCode deterministic_dot_q16_16(const int32_t *a, const int32_t *b, size_t len,
                                    uint64_t max_cycles, int64_t *out_q16_16);

/* ---- NVMe I/O submission entry builder ----
 * phys_buf_addr must be 4 KiB aligned. For transfers of more than two pages
 * the caller supplies one 4 KiB PRP list page twice: prp_list_virt is where
 * this code writes it, prp_list_phys is the address the controller reads.
 * lba_shift is log2 of the LBA size and must be in 9..16. */
StatusCode nvme_build_io_sqe(NvmeSqe *sqe, uint16_t cid, uint32_t nsid, bool is_write,
                             uint64_t phys_buf_addr, uint64_t *prp_list_virt,
                             uint64_t prp_list_phys, uint32_t byte_len,
                             uint64_t start_lba, uint16_t lba_shift);

/* ---- GPT ---- */
uint32_t crc32_ieee(const uint8_t *data, size_t len);

/* Validates a GPT header given the raw LBA bytes that hold it (normally one
 * whole logical block). The CRC covers header_size bytes, which may exceed
 * sizeof(GptHeader), so the raw sector is required. */
StatusCode validate_gpt_header(const uint8_t *sector, size_t sector_len);

/* ---- ELF64 loader ----
 * map_fn maps one 4 KiB page; unmap_fn removes one mapping and is responsible
 * for TLB invalidation. Segment bytes are copied through the direct map at
 * hhdm_offset + phys, so final page permissions (read-only, NX) never block
 * the copy. Physical backing is va - hhdm_offset for va >= hhdm_offset, else
 * identity. */
typedef StatusCode (*map_page_fn)(uint64_t virt, uint64_t phys, uint64_t flags);
typedef void (*unmap_page_fn)(uint64_t virt);

#define ELF_MAP_PRESENT (1ULL << 0)
#define ELF_MAP_WRITE   (1ULL << 1)
#define ELF_MAP_NX      (1ULL << 63)

StatusCode load_elf64_segments(const uint8_t *image, size_t image_size, uint64_t hhdm_offset,
                               map_page_fn map_fn, unmap_page_fn unmap_fn,
                               uint64_t *entry_out);

#endif /* MAAT_STORAGE_AND_ELF_H */
