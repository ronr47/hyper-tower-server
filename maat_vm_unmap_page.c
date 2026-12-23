/*
 * maat_vm_unmap_page.c — VM unmap / range-map / PMM free additions for
 * maat_tartary_32.c (staging_main_untracked).
 *
 * This is a source fragment, not a standalone translation unit. Paste it into
 * maat_tartary_32.c directly after maat_vm_map_page(). It relies on these
 * definitions from that file: PAGE_SIZE, PTE_PRESENT, PTE_FRAME_MASK,
 * page_directory_t, page_table_t, is_aligned_u(), x86_invlpg(),
 * maat_vm_map_page(), and the PMM bitmap state (g_pmm_bits, g_total_frames,
 * g_free_frames, pmm_bit_get(), pmm_bit_clear()).
 */

/* Return a frame to the PMM. Frame 0, out-of-range, misaligned and
 * already-free frames are ignored so a double free cannot inflate
 * g_free_frames. */
void maat_pmm_free_frame(uint32_t phys) {
    if (g_pmm_bits == NULL || !is_aligned_u(phys, PAGE_SIZE)) return;
    uint32_t f = phys / PAGE_SIZE;
    if (f == 0U || f >= g_total_frames || !pmm_bit_get(f)) return;
    pmm_bit_clear(f);
    g_free_frames++;
}

/* Return true if virt has a present PTE in dir. */
static bool maat_vm_is_mapped(page_directory_t *dir, uint32_t virt) {
    uint32_t pde = (*dir)[(virt >> 22) & 0x3FFU];
    if ((pde & PTE_PRESENT) == 0U) return false;
    page_table_t *pt = (page_table_t *)(uintptr_t)(pde & PTE_FRAME_MASK);
    return ((*pt)[(virt >> 12) & 0x3FFU] & PTE_PRESENT) != 0U;
}

int maat_vm_unmap_page(page_directory_t *dir, uint32_t virt, bool free_phys) {
    if (!dir || !is_aligned_u(virt, PAGE_SIZE)) return -1;
    uint32_t pde_i = (virt >> 22) & 0x3FFU;
    uint32_t pte_i = (virt >> 12) & 0x3FFU;

    uint32_t pde = (*dir)[pde_i];
    if ((pde & PTE_PRESENT) == 0U) return -1;

    page_table_t *pt = (page_table_t *)(uintptr_t)(pde & PTE_FRAME_MASK);
    uint32_t pte = (*pt)[pte_i];
    if ((pte & PTE_PRESENT) == 0U) return -1;

    uint32_t phys = pte & PTE_FRAME_MASK;
    (*pt)[pte_i] = 0U;
    x86_invlpg(virt);

    if (free_phys && phys != 0U) {
        maat_pmm_free_frame(phys);
    }
    return 0;
}

/* Map page_count consecutive pages. The whole range must be unmapped
 * beforehand: that guarantees the rollback on failure only removes mappings
 * this call created and never tears down a pre-existing one. */
int maat_vm_map_range(page_directory_t *dir, uint32_t virt_base, uint32_t phys_base,
                      size_t page_count, uint32_t flags) {
    if (!dir || page_count == 0U) return -1;
    if (!is_aligned_u(virt_base, PAGE_SIZE) || !is_aligned_u(phys_base, PAGE_SIZE)) return -1;
    if (page_count - 1U > (UINT32_MAX - virt_base) / PAGE_SIZE) return -1;
    if (page_count - 1U > (UINT32_MAX - phys_base) / PAGE_SIZE) return -1;

    for (size_t i = 0; i < page_count; i++) {
        if (maat_vm_is_mapped(dir, virt_base + (uint32_t)(i * PAGE_SIZE))) return -1;
    }

    for (size_t i = 0; i < page_count; i++) {
        uint32_t v = virt_base + (uint32_t)(i * PAGE_SIZE);
        uint32_t p = phys_base + (uint32_t)(i * PAGE_SIZE);
        if (maat_vm_map_page(dir, v, p, flags) != 0) {
            for (size_t j = 0; j < i; j++) {
                (void)maat_vm_unmap_page(dir, virt_base + (uint32_t)(j * PAGE_SIZE), false);
            }
            return -1;
        }
    }
    return 0;
}

/* Stateless 16-bit Galois LFSR, x^16 + x^14 + x^13 + x^11 + 1 (taps 0xB400).
 * Named lfsr16_next so it does not collide with the existing stateful
 * lfsr16_step(void) in maat_tartary_32.c. */
static inline uint16_t lfsr16_next(uint16_t state) {
    uint16_t lsb = state & 1U;
    state >>= 1;
    if (lsb != 0U) {
        state ^= 0xB400U;
    }
    return state;
}
