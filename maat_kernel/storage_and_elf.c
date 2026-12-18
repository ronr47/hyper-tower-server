/* storage_and_elf.c — Freestanding DMA transfer helper, GPT check, ELF64 loader, and compute arena */
#include "storage_and_elf.h"

#define PAGE_SIZE_4K 4096u
#define PAGE_MASK_4K ((uint64_t)PAGE_SIZE_4K - 1u)
#define ARENA_CAP_BYTES (64u * 1024u)
#define ELF_MAX_TRACKED_PAGES 2048u

#define EI_CLASS     4
#define EI_DATA      5
#define EI_VERSION   6
#define ELFCLASS64   2
#define ELFDATA2LSB  1
#define EV_CURRENT   1
#define ET_EXEC      2
#define EM_X86_64    62

#define GPT_HEADER_CRC_OFFSET 16u
#define GPT_MAX_HEADER_BYTES  512u

/* Static 64-byte aligned arena for deterministic compute / inference loops */
static ALIGNED(64) uint8_t g_compute_arena[ARENA_CAP_BYTES];
static size_t g_arena_offset = 0;

void *arena_alloc_aligned(size_t size, size_t align) {
    if (size == 0 || align == 0 || (align & (align - 1u)) != 0) {
        return NULL;
    }
    if (align < 64u) {
        align = 64u;
    }
    if (align > ARENA_CAP_BYTES) {
        return NULL;
    }
    size_t aligned_off = (g_arena_offset + (align - 1u)) & ~(align - 1u);
    if (aligned_off > ARENA_CAP_BYTES || size > (ARENA_CAP_BYTES - aligned_off)) {
        return NULL; /* Explicit cap overflow guard */
    }
    void *ptr = &g_compute_arena[aligned_off];
    g_arena_offset = aligned_off + size;
    return ptr;
}

void arena_reset(void) {
    g_arena_offset = 0;
}

size_t arena_mark(void) {
    return g_arena_offset;
}

void arena_release(size_t mark) {
    if (mark <= g_arena_offset) {
        g_arena_offset = mark;
    }
}

size_t arena_used(void) {
    return g_arena_offset;
}

bool sse_selftest(void) {
    volatile double x = 1.5;
    volatile double y = x * 2.0 + 0.25;
    return y == 3.25;
}

static inline uint64_t rotl64(uint64_t x, int k) {
    return (x << k) | (x >> (64 - k));
}

uint64_t xoshiro256_next(Xoshiro256State *st) {
    const uint64_t result = rotl64(st->s[1] * 5ULL, 7) * 9ULL;
    const uint64_t t = st->s[1] << 17;

    st->s[2] ^= st->s[0];
    st->s[3] ^= st->s[1];
    st->s[1] ^= st->s[2];
    st->s[0] ^= st->s[3];
    st->s[2] ^= t;
    st->s[3] = rotl64(st->s[3], 45);
    return result;
}

StatusCode deterministic_dot_q16_16(
    const int32_t *a,
    const int32_t *b,
    size_t len,
    uint64_t max_cycles,
    int64_t *out_q16_16
) {
    if (!a || !b || !out_q16_16 || len == 0) {
        return STATUS_ERR_ARG;
    }
    uint64_t start = rdtscp_cycles(NULL);
    int64_t acc = 0;

    for (size_t i = 0; i < len; i++) {
        /* int32 x int32 always fits in int64; GCC's >> on negatives is arithmetic */
        int64_t prod = ((int64_t)a[i] * (int64_t)b[i]) >> 16;
        if (__builtin_add_overflow(acc, prod, &acc)) {
            return STATUS_ERR_OVERFLOW;
        }
    }

    uint64_t elapsed = rdtscp_cycles(NULL) - start;
    if (max_cycles > 0 && elapsed > max_cycles) {
        return STATUS_ERR_HW_TIMEOUT; /* Cycle budget exceeded */
    }

    *out_q16_16 = acc;
    return STATUS_OK;
}

StatusCode nvme_build_io_sqe(
    NvmeSqe *sqe,
    uint16_t cid,
    uint32_t nsid,
    bool is_write,
    uint64_t phys_buf_addr,
    uint64_t *prp_list_virt,
    uint64_t prp_list_phys,
    uint32_t byte_len,
    uint64_t start_lba,
    uint16_t lba_shift
) {
    if (!sqe || phys_buf_addr == 0 || byte_len == 0) {
        return STATUS_ERR_ARG;
    }
    if (lba_shift < 9u || lba_shift > 16u) {
        return STATUS_ERR_ARG;
    }
    /* PRP1 must be 4KiB page aligned in this builder */
    if ((phys_buf_addr & PAGE_MASK_4K) != 0) {
        return STATUS_ERR_ALIGN;
    }

    uint64_t sector_size = 1ULL << lba_shift;
    if (((uint64_t)byte_len & (sector_size - 1ULL)) != 0) {
        return STATUS_ERR_ALIGN; /* transfers are whole logical blocks */
    }
    uint64_t blocks = (uint64_t)byte_len >> lba_shift;
    if (blocks == 0 || blocks > 65536ULL) {
        return STATUS_ERR_OVERFLOW;
    }
    if (start_lba > UINT64_MAX - (blocks - 1ULL)) {
        return STATUS_ERR_OVERFLOW;
    }

    uint64_t num_pages = ((uint64_t)byte_len + PAGE_MASK_4K) / PAGE_SIZE_4K;
    if (phys_buf_addr > UINT64_MAX - num_pages * PAGE_SIZE_4K) {
        return STATUS_ERR_OVERFLOW;
    }
    uint64_t prp2 = 0;

    if (num_pages == 2) {
        prp2 = phys_buf_addr + PAGE_SIZE_4K;
    } else if (num_pages > 2) {
        if (!prp_list_virt || prp_list_phys == 0) {
            return STATUS_ERR_ARG;
        }
        if (((uintptr_t)prp_list_virt & PAGE_MASK_4K) != 0 || (prp_list_phys & PAGE_MASK_4K) != 0) {
            return STATUS_ERR_ALIGN;
        }
        /* Max 512 entries fit in one 4 KiB PRP list page (no list chaining) */
        uint64_t extra_pages = num_pages - 1u;
        if (extra_pages > 512u) {
            return STATUS_ERR_OVERFLOW;
        }
        for (uint64_t idx = 0; idx < extra_pages; idx++) {
            prp_list_virt[idx] = phys_buf_addr + ((idx + 1u) * PAGE_SIZE_4K);
        }
        barrier_sfence();
        prp2 = prp_list_phys;
    }

    for (size_t i = 0; i < sizeof(*sqe); i++) {
        ((uint8_t *)sqe)[i] = 0;
    }
    sqe->opc = is_write ? NVME_OPC_WRITE : NVME_OPC_READ;
    sqe->cid = cid;
    sqe->nsid = nsid;
    sqe->prp1 = phys_buf_addr;
    sqe->prp2 = prp2;
    sqe->slba = start_lba;
    sqe->nlb = (uint16_t)(blocks - 1ULL); /* 0-based count */

    barrier_sfence();
    return STATUS_OK;
}

/* Standard IEEE 802.3 CRC32 (tableless bitwise) for GPT header validation */
uint32_t crc32_ieee(const uint8_t *data, size_t len) {
    uint32_t crc = 0xFFFFFFFFu;
    for (size_t i = 0; i < len; i++) {
        crc ^= (uint32_t)data[i];
        for (int b = 0; b < 8; b++) {
            uint32_t mask = (crc & 1u) ? 0xEDB88320u : 0u;
            crc = (crc >> 1) ^ mask;
        }
    }
    return ~crc;
}

StatusCode validate_gpt_header(const uint8_t *sector, size_t sector_len) {
    if (!sector || sector_len < sizeof(GptHeader)) {
        return STATUS_ERR_ARG;
    }
    const GptHeader *hdr = (const GptHeader *)sector;

    /* Signature "EFI PART" */
    const uint8_t sig[8] = { 'E', 'F', 'I', ' ', 'P', 'A', 'R', 'T' };
    for (size_t i = 0; i < 8; i++) {
        if (hdr->signature[i] != sig[i]) {
            return STATUS_ERR_CORRUPT;
        }
    }
    uint32_t header_size = hdr->header_size;
    if (header_size < sizeof(GptHeader) || header_size > GPT_MAX_HEADER_BYTES ||
        header_size > sector_len) {
        return STATUS_ERR_CORRUPT;
    }

    /* CRC over header_size bytes with the CRC field itself zeroed */
    uint8_t copy[GPT_MAX_HEADER_BYTES];
    for (uint32_t i = 0; i < header_size; i++) {
        copy[i] = sector[i];
    }
    for (uint32_t i = 0; i < 4u; i++) {
        copy[GPT_HEADER_CRC_OFFSET + i] = 0;
    }
    if (crc32_ieee(copy, header_size) != hdr->header_crc32) {
        return STATUS_ERR_CORRUPT;
    }
    if (hdr->first_usable_lba > hdr->last_usable_lba) {
        return STATUS_ERR_CORRUPT;
    }
    /* Entry size must be 128 * 2^n */
    uint32_t esz = hdr->size_of_partition_entry;
    if (esz < 128u || (esz & (esz - 1u)) != 0) {
        return STATUS_ERR_CORRUPT;
    }
    return STATUS_OK;
}

static uint64_t elf_va_to_pa(uint64_t va, uint64_t hhdm_offset) {
    return (va >= hhdm_offset) ? (va - hhdm_offset) : va;
}

/* ELF64 PT_LOAD loader with bounds checks and rollback on failure.
 * PT_LOAD segments must be sorted by p_vaddr and must not share pages (a
 * shared page would need two different permission sets). */
StatusCode load_elf64_segments(
    const uint8_t *image,
    size_t image_size,
    uint64_t hhdm_offset,
    map_page_fn map_fn,
    unmap_page_fn unmap_fn,
    uint64_t *entry_out
) {
    if (!image || !map_fn || !unmap_fn || !entry_out) {
        return STATUS_ERR_ARG;
    }
    if (image_size < sizeof(Elf64_Ehdr)) {
        return STATUS_ERR_CORRUPT;
    }

    const Elf64_Ehdr *eh = (const Elf64_Ehdr *)image;
    if (eh->e_ident[0] != ELF_MAGIC_0 || eh->e_ident[1] != ELF_MAGIC_1 ||
        eh->e_ident[2] != ELF_MAGIC_2 || eh->e_ident[3] != ELF_MAGIC_3 ||
        eh->e_ident[EI_CLASS] != ELFCLASS64 || eh->e_ident[EI_DATA] != ELFDATA2LSB ||
        eh->e_ident[EI_VERSION] != EV_CURRENT) {
        return STATUS_ERR_CORRUPT;
    }
    if (eh->e_type != ET_EXEC || eh->e_machine != EM_X86_64) {
        return STATUS_ERR_CORRUPT;
    }
    if (eh->e_phentsize != sizeof(Elf64_Phdr)) {
        return STATUS_ERR_CORRUPT;
    }

    uint64_t ph_table_bytes = (uint64_t)eh->e_phnum * (uint64_t)eh->e_phentsize;
    if (eh->e_phoff > image_size || ph_table_bytes > (uint64_t)image_size - eh->e_phoff) {
        return STATUS_ERR_CORRUPT;
    }

    /* Rollback list lives in the arena only for the duration of this call */
    size_t arena_at_entry = arena_mark();
    uint64_t *mapped_vaddrs = (uint64_t *)arena_alloc_aligned(
        ELF_MAX_TRACKED_PAGES * sizeof(uint64_t), 64u);
    if (!mapped_vaddrs) {
        return STATUS_ERR_NOMEM;
    }
    size_t mapped_count = 0;
    uint64_t prev_end_page = 0;
    bool entry_in_exec_segment = false;
    StatusCode status = STATUS_ERR_CORRUPT;

    const Elf64_Phdr *phdrs = (const Elf64_Phdr *)(image + eh->e_phoff);
    for (uint16_t i = 0; i < eh->e_phnum; i++) {
        const Elf64_Phdr *ph = &phdrs[i];
        if (ph->p_type != PT_LOAD_TYPE || ph->p_memsz == 0) {
            continue;
        }
        status = STATUS_ERR_CORRUPT;
        if (ph->p_filesz > ph->p_memsz) {
            goto rollback;
        }
        if (ph->p_offset > image_size || ph->p_filesz > (uint64_t)image_size - ph->p_offset) {
            goto rollback;
        }
        if (ph->p_vaddr > UINT64_MAX - ph->p_memsz) {
            goto rollback;
        }
        uint64_t seg_end_addr = ph->p_vaddr + ph->p_memsz;
        if (seg_end_addr > UINT64_MAX - PAGE_MASK_4K) {
            goto rollback;
        }
        /* A segment may not straddle the identity/HHDM translation boundary */
        if (ph->p_vaddr < hhdm_offset && seg_end_addr > hhdm_offset) {
            goto rollback;
        }

        /* Enforce W^X: never allow simultaneous write and execute */
        bool is_exec = (ph->p_flags & PF_X_FLAG) != 0;
        bool is_write = (ph->p_flags & PF_W_FLAG) != 0;
        if (is_exec && is_write) {
            goto rollback;
        }

        uint64_t flags = ELF_MAP_PRESENT;
        if (is_write) {
            flags |= ELF_MAP_WRITE;
        }
        if (!is_exec) {
            flags |= ELF_MAP_NX;
        }

        uint64_t seg_start_page = ph->p_vaddr & ~PAGE_MASK_4K;
        uint64_t seg_end_page = (seg_end_addr + PAGE_MASK_4K) & ~PAGE_MASK_4K;
        if (mapped_count > 0 && seg_start_page < prev_end_page) {
            goto rollback; /* unsorted or page-sharing segments */
        }

        for (uint64_t va = seg_start_page; va < seg_end_page; va += PAGE_SIZE_4K) {
            if (mapped_count >= ELF_MAX_TRACKED_PAGES) {
                status = STATUS_ERR_NOMEM;
                goto rollback;
            }
            if (map_fn(va, elf_va_to_pa(va, hhdm_offset), flags) != STATUS_OK) {
                status = STATUS_ERR_MAP;
                goto rollback;
            }
            mapped_vaddrs[mapped_count++] = va;
        }
        prev_end_page = seg_end_page;

        if (is_exec && eh->e_entry >= ph->p_vaddr && eh->e_entry < seg_end_addr) {
            entry_in_exec_segment = true;
        }

        /* Copy through the writable direct map, then zero-fill the .bss tail */
        uint8_t *dst = (uint8_t *)(uintptr_t)(hhdm_offset + elf_va_to_pa(ph->p_vaddr, hhdm_offset));
        const uint8_t *src = image + ph->p_offset;
        for (uint64_t b = 0; b < ph->p_filesz; b++) {
            dst[b] = src[b];
        }
        for (uint64_t b = ph->p_filesz; b < ph->p_memsz; b++) {
            dst[b] = 0;
        }
    }

    if (!entry_in_exec_segment) {
        status = STATUS_ERR_CORRUPT;
        goto rollback;
    }

    barrier_sfence();
    *entry_out = eh->e_entry;
    arena_release(arena_at_entry);
    return STATUS_OK;

rollback:
    for (size_t k = 0; k < mapped_count; k++) {
        unmap_fn(mapped_vaddrs[k]);
    }
    barrier_mfence();
    arena_release(arena_at_entry);
    return status;
}
