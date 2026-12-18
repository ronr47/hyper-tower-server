/* elf_load.c — see elf_load.h. */
#include "elf_load.h"

#define PAGE      4096u
#define PAGE_MASK 0xFFFull

enum {
    PT_LOAD_ = 1, PT_DYNAMIC_ = 2, PT_INTERP_ = 3, PT_TLS_ = 7,
    PF_X_ = 1, PF_W_ = 2,
    ET_EXEC_ = 2, EM_X86_64_ = 62, EHDR_SIZE = 64, PHDR_SIZE = 56
};

typedef struct {
    uint64_t off, va, filesz, memsz;
    uint32_t prot;
} Seg;

static uint16_t rd16(const volatile uint8_t *p) {
    return (uint16_t)(p[0] | (p[1] << 8));
}

static uint32_t rd32(const volatile uint8_t *p) {
    return (uint32_t)rd16(p) | ((uint32_t)rd16(p + 2) << 16);
}

static uint64_t rd64(const volatile uint8_t *p) {
    return (uint64_t)rd32(p) | ((uint64_t)rd32(p + 4) << 32);
}

static volatile uint8_t *phys(const ElfLoadEnv *e, uint64_t pa) {
    return (volatile uint8_t *)(uintptr_t)(e->hhdm + pa);
}

/* Parse and check the headers in the first page; fills segs, *nsegs, *extent. */
static StatusCode parse(const ElfLoadEnv *e, const volatile uint8_t *h, uint64_t part_bytes,
                        Seg *segs, uint32_t *nsegs, uint64_t *extent, uint64_t *entry) {
    if (h[0] != 0x7F || h[1] != 'E' || h[2] != 'L' || h[3] != 'F' || h[4] != 2 /* 64-bit */ ||
        h[5] != 1 /* little endian */ || h[6] != 1 || rd16(h + 16) != ET_EXEC_ ||
        rd16(h + 18) != EM_X86_64_ || rd32(h + 20) != 1 || rd16(h + 52) != EHDR_SIZE ||
        rd16(h + 54) != PHDR_SIZE) {
        return STATUS_ERR_CORRUPT;
    }
    uint64_t phoff = rd64(h + 32);
    uint16_t phnum = rd16(h + 56);
    if (phnum == 0 || phoff < EHDR_SIZE || phoff > PAGE || (uint64_t)phnum * PHDR_SIZE > PAGE - phoff) {
        return STATUS_ERR_CORRUPT;
    }
    *entry = rd64(h + 24);
    *nsegs = 0;
    *extent = 0;
    uint64_t file_cap = part_bytes < e->max_file_bytes ? part_bytes : e->max_file_bytes;
    for (uint16_t i = 0; i < phnum; i++) {
        const volatile uint8_t *ph = h + phoff + (uint64_t)i * PHDR_SIZE;
        uint32_t type = rd32(ph), flags = rd32(ph + 4);
        if (type == PT_DYNAMIC_ || type == PT_INTERP_ || type == PT_TLS_) {
            return STATUS_ERR_ARG;
        }
        Seg s = { rd64(ph + 8), rd64(ph + 16), rd64(ph + 32), rd64(ph + 40), 0 };
        if (type != PT_LOAD_ || s.memsz == 0) {
            continue;
        }
        if ((flags & PF_W_) && (flags & PF_X_)) {
            return STATUS_ERR_PERM;
        }
        s.prot = (flags & PF_W_) ? VMM_PROT_W : (flags & PF_X_) ? VMM_PROT_X : VMM_PROT_R;
        if (s.filesz > s.memsz || (s.filesz && (s.off > file_cap || s.filesz > file_cap - s.off))) {
            return STATUS_ERR_ARG;
        }
        if (s.va < e->va_min || s.va > e->va_max || s.memsz > e->va_max - s.va) {
            return STATUS_ERR_ARG;
        }
        for (uint32_t k = 0; k < *nsegs; k++) {
            if (s.va < segs[k].va + segs[k].memsz && segs[k].va < s.va + s.memsz) {
                return STATUS_ERR_ARG;                       /* overlapping segments */
            }
        }
        if (*nsegs == ELF_MAX_LOADS) {
            return STATUS_ERR_OVERFLOW;
        }
        segs[(*nsegs)++] = s;
        if (s.filesz && s.off + s.filesz > *extent) {
            *extent = s.off + s.filesz;
        }
    }
    if (*nsegs == 0) {
        return STATUS_ERR_CORRUPT;
    }
    for (uint32_t k = 0; k < *nsegs; k++) {
        if (segs[k].prot == VMM_PROT_X && *entry >= segs[k].va && *entry - segs[k].va < segs[k].memsz) {
            return STATUS_OK;
        }
    }
    return STATUS_ERR_ARG;                                   /* entry not in executable code */
}

/* Unmap the first `mapped` pages, free every frame, empty the record. */
static void rollback(const ElfLoadEnv *e, ElfImage *img, uint32_t mapped) {
    for (uint32_t i = 0; i < img->npages; i++) {
        bool ok = true;
        if (i < mapped) {
            uint64_t pa = 0;
            ok = vmm_unmap_4k(e->vmm, img->pages[i].va, &pa) == STATUS_OK && pa == img->pages[i].pa;
        }
        if (ok) {
            (void)pmm_free(e->pmm, img->pages[i].pa);
        }
    }
    img->npages = 0;
}

/* Page record for va, allocating and zeroing a frame if new. */
static StatusCode page_for(const ElfLoadEnv *e, ElfImage *img, uint64_t va, uint32_t prot,
                           uint64_t *pa_out) {
    for (uint32_t i = 0; i < img->npages; i++) {
        if (img->pages[i].va == va) {
            if (img->pages[i].prot != prot) {
                return STATUS_ERR_PERM;                       /* shared page, conflicting rights */
            }
            *pa_out = img->pages[i].pa;
            return STATUS_OK;
        }
    }
    if (img->npages == ELF_MAX_PAGES) {
        return STATUS_ERR_OVERFLOW;
    }
    uint64_t pa = pmm_alloc(e->pmm);
    if (pa == 0) {
        return STATUS_ERR_NOMEM;
    }
    volatile uint64_t *z = (volatile uint64_t *)phys(e, pa);
    for (unsigned i = 0; i < PAGE / 8u; i++) {
        z[i] = 0;
    }
    img->pages[img->npages++] = (ElfPage){ va, pa, prot };
    *pa_out = pa;
    return STATUS_OK;
}

static StatusCode fill(const ElfLoadEnv *e, ElfImage *img, const Seg *s, uint64_t file_pa) {
    uint64_t end = s->va + s->memsz;
    for (uint64_t pva = s->va & ~PAGE_MASK; pva < end; pva += PAGE) {
        uint64_t pa = 0;
        StatusCode rc = page_for(e, img, pva, s->prot, &pa);
        if (rc != STATUS_OK) {
            return rc;
        }
        /* File bytes of this segment that land in this page. */
        uint64_t lo = s->va > pva ? s->va : pva;
        uint64_t hi = s->va + s->filesz < pva + PAGE ? s->va + s->filesz : pva + PAGE;
        volatile uint8_t *dst = phys(e, pa);
        const volatile uint8_t *src = phys(e, file_pa + s->off);
        for (uint64_t va = lo; va < hi; va++) {
            dst[va - pva] = src[va - s->va];
        }
    }
    return STATUS_OK;
}

static bool env_ok(const ElfLoadEnv *e) {
    return e && e->vmm && e->pmm && e->va_min < e->va_max && (e->va_min & PAGE_MASK) == 0 &&
           (e->va_max & PAGE_MASK) == 0 && e->max_file_bytes >= PAGE &&
           e->max_file_bytes <= (uint64_t)ELF_MAX_PAGES * PAGE * 4u;
}

StatusCode elf_load_part(const ElfLoadEnv *e, const BlkPart *part, ElfImage *img) {
    if (!env_ok(e) || !part || !part->dev || !img) {
        return STATUS_ERR_ARG;
    }
    img->npages = 0;
    const uint32_t bs = part->dev->block_size;
    if (bs == 0 || PAGE % bs != 0 || part->nblocks > UINT64_MAX / bs || part->nblocks * bs < PAGE) {
        return STATUS_ERR_ARG;
    }
    const uint64_t part_bytes = part->nblocks * bs;

    uint64_t hdr = pmm_alloc(e->pmm);
    if (hdr == 0) {
        return STATUS_ERR_NOMEM;
    }
    Seg segs[ELF_MAX_LOADS];
    uint32_t nsegs = 0;
    uint64_t extent = 0, entry = 0;
    StatusCode rc = blk_part_rw(part, 0, PAGE / bs, &hdr, 1, false);
    if (rc == STATUS_OK) {
        rc = parse(e, phys(e, hdr), part_bytes, segs, &nsegs, &extent, &entry);
    }
    (void)pmm_free(e->pmm, hdr);
    if (rc != STATUS_OK) {
        return rc;
    }

    /* File bytes of every segment, read into one contiguous run. */
    uint64_t file_pa = 0, file_frames = 0;
    if (extent) {
        uint64_t blocks = (extent + bs - 1u) / bs;
        file_frames = (blocks * bs + PAGE - 1u) / PAGE;
        file_pa = pmm_alloc_contig(e->pmm, file_frames);
        if (file_pa == 0) {
            return STATUS_ERR_NOMEM;
        }
        rc = blk_part_rw_contig(part, 0, blocks, file_pa, false);
    }
    for (uint32_t k = 0; rc == STATUS_OK && k < nsegs; k++) {
        rc = fill(e, img, &segs[k], file_pa);
    }
    if (file_pa) {
        (void)pmm_free_contig(e->pmm, file_pa, file_frames);
    }

    /* Map only once every page holds its final contents. */
    uint32_t mapped = 0;
    for (; rc == STATUS_OK && mapped < img->npages; mapped++) {
        rc = vmm_map_4k(e->vmm, img->pages[mapped].va, img->pages[mapped].pa, img->pages[mapped].prot);
        if (rc != STATUS_OK) {
            break;
        }
    }
    if (rc != STATUS_OK) {
        rollback(e, img, mapped);
        return rc;
    }
    img->entry = entry;
    img->va_lo = UINT64_MAX;
    img->va_hi = 0;
    for (uint32_t i = 0; i < img->npages; i++) {
        img->va_lo = img->pages[i].va < img->va_lo ? img->pages[i].va : img->va_lo;
        img->va_hi = img->pages[i].va + PAGE > img->va_hi ? img->pages[i].va + PAGE : img->va_hi;
    }
    return STATUS_OK;
}

StatusCode elf_unload(const ElfLoadEnv *e, ElfImage *img) {
    if (!e || !e->vmm || !e->pmm || !img || img->npages > ELF_MAX_PAGES) {
        return STATUS_ERR_ARG;
    }
    StatusCode first = STATUS_OK;
    for (uint32_t i = 0; i < img->npages; i++) {
        uint64_t pa = 0;
        StatusCode rc = vmm_unmap_4k(e->vmm, img->pages[i].va, &pa);
        if (rc == STATUS_OK && pa != img->pages[i].pa) {
            rc = STATUS_ERR_CORRUPT;                          /* someone remapped it: not ours to free */
        }
        if (rc == STATUS_OK) {
            rc = pmm_free(e->pmm, img->pages[i].pa);
        }
        if (first == STATUS_OK) {
            first = rc;
        }
    }
    img->npages = 0;
    return first;
}
