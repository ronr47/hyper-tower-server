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

int maat_vm_map_range(page_directory_t *dir, uint32_t virt_base, uint32_t phys_base,
                      size_t page_count, uint32_t flags) {
    if (!dir || page_count == 0U) return -1;
    if (!is_aligned_u(virt_base, PAGE_SIZE) || !is_aligned_u(phys_base, PAGE_SIZE)) return -1;
    if (page_count > (UINT32_MAX - virt_base) / PAGE_SIZE) return -1;
    if (page_count > (UINT32_MAX - phys_base) / PAGE_SIZE) return -1;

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

static inline uint16_t lfsr16_step(uint16_t state) {
    uint16_t lsb = state & 1U;
    state >>= 1;
    if (lsb != 0U) {
        /* x^16 + x^14 + x^13 + x^11 + 1 in right-shift Galois form */
        state ^= 0xB400U;
    }
    return state;
}
