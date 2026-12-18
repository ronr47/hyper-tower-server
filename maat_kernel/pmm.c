/* pmm.c — physical frame allocator fed by the Multiboot memory map. See pmm.h. */
#include "pmm.h"

#define MB1_MAGIC     0x2BADB002u
#define MB2_MAGIC     0x36D76289u
#define MB2_MAX_INFO  (1u << 20)

static uint32_t rd32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static uint64_t rd64(const uint8_t *p) {
    return (uint64_t)rd32(p) | ((uint64_t)rd32(p + 4) << 32);
}

static uint64_t up(uint64_t v) {
    return v > UINT64_MAX - (PMM_PAGE - 1u) ? UINT64_MAX & ~(PMM_PAGE - 1u)
                                            : (v + PMM_PAGE - 1u) & ~(PMM_PAGE - 1u);
}
static uint64_t down(uint64_t v) {
    return v & ~(PMM_PAGE - 1u);
}

/* Portable popcount: -march=x86-64 has no POPCNT, and __builtin_popcountll
 * would call libgcc, which the kernel does not link. */
static uint64_t popcount64(uint64_t x) {
    uint64_t n = 0;
    for (; x; x &= x - 1u) {
        n++;
    }
    return n;
}

static bool bit(const uint64_t *bm, uint64_t f) {
    return (bm[f >> 6] >> (f & 63u)) & 1u;
}
static void bit_set(uint64_t *bm, uint64_t f) {
    bm[f >> 6] |= 1ULL << (f & 63u);
}
static void bit_clr(uint64_t *bm, uint64_t f) {
    bm[f >> 6] &= ~(1ULL << (f & 63u));
}

/* Region end clipped to [0, limit], with overflow treated as "to limit". */
static uint64_t region_end(const PmmRegion *r, uint64_t limit) {
    uint64_t e = r->length > UINT64_MAX - r->base ? UINT64_MAX : r->base + r->length;
    return e > limit ? limit : e;
}

static bool overlaps(uint64_t a0, uint64_t a1, uint64_t b0, uint64_t b1) {
    return a0 < b1 && b0 < a1;
}

/* First page-aligned [pa, pa + bytes) inside an available region that touches
 * no non-available region, no reserved span and nothing below 1 MiB. */
static uint64_t place_bitmaps(const PmmConfig *c, uint64_t bytes, uint64_t limit) {
    for (size_t i = 0; i < c->nregions; i++) {
        const PmmRegion *r = &c->regions[i];
        if (r->type != PMM_MEM_AVAILABLE || r->length == 0) {
            continue;
        }
        uint64_t end = down(region_end(r, limit));
        uint64_t pa = up(r->base < PMM_LOW_RESERVED ? PMM_LOW_RESERVED : r->base);
        while (pa < end && bytes <= end - pa) {
            uint64_t bump = 0;
            for (size_t j = 0; j < c->nregions; j++) {
                const PmmRegion *o = &c->regions[j];
                if (o->type != PMM_MEM_AVAILABLE && o->length &&
                    overlaps(pa, pa + bytes, o->base, region_end(o, UINT64_MAX))) {
                    uint64_t e = up(region_end(o, UINT64_MAX));
                    bump = e > bump ? e : bump;
                }
            }
            for (size_t j = 0; j < c->nreserved; j++) {
                const PmmSpan *s = &c->reserved[j];
                if (s->end > s->start && overlaps(pa, pa + bytes, s->start, s->end)) {
                    uint64_t e = up(s->end);
                    bump = e > bump ? e : bump;
                }
            }
            if (bump == 0) {
                return pa;
            }
            pa = bump;
        }
    }
    return 0;
}

static void clear_span(Pmm *p, uint64_t start, uint64_t end) {
    uint64_t f0 = down(start) / PMM_PAGE;
    uint64_t f1 = up(end) / PMM_PAGE;
    if (f1 > p->nframes) {
        f1 = p->nframes;
    }
    for (uint64_t f = f0; f < f1; f++) {
        bit_clr(p->usable, f);
    }
}

StatusCode pmm_init(Pmm *p, const PmmConfig *c) {
    if (!p || !c || !c->regions || c->nregions == 0 || (c->nreserved && !c->reserved) ||
        c->max_pa < 2 * PMM_PAGE) {
        return STATUS_ERR_ARG;
    }
    uint64_t limit = down(c->max_pa);
    uint64_t top = 0;
    for (size_t i = 0; i < c->nregions; i++) {
        if (c->regions[i].type == PMM_MEM_AVAILABLE && c->regions[i].length) {
            uint64_t e = down(region_end(&c->regions[i], limit));
            top = e > top ? e : top;
        }
    }
    if (top <= PMM_LOW_RESERVED) {
        return STATUS_ERR_NOMEM;
    }
    Pmm n = { 0 };
    n.nframes = top / PMM_PAGE;
    n.nwords = (n.nframes + 63u) / 64u;
    n.bitmap_bytes = up(2u * n.nwords * sizeof(uint64_t));
    n.bitmap_pa = place_bitmaps(c, n.bitmap_bytes, limit);
    if (n.bitmap_pa == 0) {
        return STATUS_ERR_NOMEM;
    }
    n.usable = (uint64_t *)(uintptr_t)(c->hhdm + n.bitmap_pa);
    n.free = n.usable + n.nwords;
    for (uint64_t w = 0; w < 2u * n.nwords; w++) {
        n.usable[w] = 0;
    }

    /* Available RAM, aligned inward... */
    for (size_t i = 0; i < c->nregions; i++) {
        const PmmRegion *r = &c->regions[i];
        if (r->type != PMM_MEM_AVAILABLE || r->length == 0 || r->base >= top) {
            continue;
        }
        uint64_t f0 = up(r->base) / PMM_PAGE;
        uint64_t f1 = down(region_end(r, top)) / PMM_PAGE;
        for (uint64_t f = f0; f < f1; f++) {
            bit_set(n.usable, f);
        }
    }
    /* ...minus everything reserved, aligned outward. Reserved wins overlaps. */
    for (size_t i = 0; i < c->nregions; i++) {
        const PmmRegion *r = &c->regions[i];
        if (r->type != PMM_MEM_AVAILABLE && r->length && r->base < top) {
            clear_span(&n, r->base, region_end(r, top));
        }
    }
    for (size_t i = 0; i < c->nreserved; i++) {
        if (c->reserved[i].end > c->reserved[i].start && c->reserved[i].start < top) {
            clear_span(&n, c->reserved[i].start, c->reserved[i].end);
        }
    }
    clear_span(&n, 0, PMM_LOW_RESERVED);
    clear_span(&n, n.bitmap_pa, n.bitmap_pa + n.bitmap_bytes);

    for (uint64_t w = 0; w < n.nwords; w++) {
        n.free[w] = n.usable[w];
        n.usable_count += popcount64(n.usable[w]);
    }
    n.free_count = n.usable_count;
    n.hint = 0;
    *p = n;
    return STATUS_OK;
}

uint64_t pmm_alloc(Pmm *p) {
    if (!p || !p->free || p->free_count == 0) {
        return 0;
    }
    uint64_t start = p->hint < p->nwords ? p->hint : 0;
    for (uint64_t k = 0; k < p->nwords; k++) {
        uint64_t w = start + k;
        if (w >= p->nwords) {
            w -= p->nwords;            /* wrap: lower words are searched too */
        }
        if (p->free[w] == 0) {
            continue;
        }
        uint64_t f = w * 64u + (uint64_t)__builtin_ctzll(p->free[w]);
        bit_clr(p->free, f);
        p->free_count--;
        p->hint = w;
        return f * PMM_PAGE;
    }
    return 0;   /* free_count said otherwise: unreachable unless the bitmap is corrupt */
}

StatusCode pmm_free(Pmm *p, uint64_t pa) {
    if (!p || !p->free || (pa & (PMM_PAGE - 1u)) != 0 || pa / PMM_PAGE >= p->nframes) {
        return STATUS_ERR_ARG;
    }
    uint64_t f = pa / PMM_PAGE;
    if (!bit(p->usable, f)) {
        return STATUS_ERR_PERM;
    }
    if (bit(p->free, f)) {
        return STATUS_ERR_CORRUPT;
    }
    bit_set(p->free, f);
    p->free_count++;
    if ((f >> 6) < p->hint) {
        p->hint = f >> 6;
    }
    return STATUS_OK;
}

uint64_t pmm_alloc_contig(Pmm *p, uint64_t count) {
    if (!p || !p->free || count == 0 || count > p->free_count) {
        return 0;
    }
    uint64_t run = 0, start = 0;
    for (uint64_t f = 0; f < p->nframes; f++) {
        if ((f & 63u) == 0 && p->free[f >> 6] == 0) {
            run = 0;
            f += 63;               /* whole word taken: skip it */
            continue;
        }
        if (!bit(p->free, f)) {
            run = 0;
            continue;
        }
        if (run++ == 0) {
            start = f;
        }
        if (run == count) {
            for (uint64_t k = start; k < start + count; k++) {
                bit_clr(p->free, k);
            }
            p->free_count -= count;
            return start * PMM_PAGE;
        }
    }
    return 0;
}

StatusCode pmm_free_contig(Pmm *p, uint64_t pa, uint64_t count) {
    if (!p || !p->free || count == 0 || (pa & (PMM_PAGE - 1u)) != 0 || pa / PMM_PAGE >= p->nframes ||
        count > p->nframes - pa / PMM_PAGE) {
        return STATUS_ERR_ARG;
    }
    uint64_t f0 = pa / PMM_PAGE;
    for (uint64_t f = f0; f < f0 + count; f++) {
        if (!bit(p->usable, f)) {
            return STATUS_ERR_PERM;
        }
        if (bit(p->free, f)) {
            return STATUS_ERR_CORRUPT;
        }
    }
    for (uint64_t f = f0; f < f0 + count; f++) {
        bit_set(p->free, f);
    }
    p->free_count += count;
    if ((f0 >> 6) < p->hint) {
        p->hint = f0 >> 6;
    }
    return STATUS_OK;
}

bool pmm_is_usable(const Pmm *p, uint64_t pa) {
    return p && p->usable && (pa & (PMM_PAGE - 1u)) == 0 && pa / PMM_PAGE < p->nframes &&
           bit(p->usable, pa / PMM_PAGE);
}

uint64_t pmm_vmm_alloc(void *ctx) {
    return pmm_alloc((Pmm *)ctx);
}

void pmm_vmm_free(void *ctx, uint64_t pa) {
    Pmm *p = (Pmm *)ctx;
    if (pmm_free(p, pa) != STATUS_OK && p) {
        p->bad_frees++;
    }
}

/* ---------------- Multiboot memory map ---------------- */
static StatusCode add_region(PmmBootMap *m, uint64_t base, uint64_t len, uint32_t type) {
    if (len == 0) {
        return STATUS_OK;
    }
    if (m->nregions >= PMM_MAX_REGIONS) {
        return STATUS_ERR_OVERFLOW;
    }
    m->regions[m->nregions++] = (PmmRegion){ base, len, type == 1u ? PMM_MEM_AVAILABLE : type };
    if (type == 0) {
        m->regions[m->nregions - 1].type = PMM_MEM_RESERVED;
    }
    return STATUS_OK;
}

static StatusCode add_span(PmmBootMap *m, uint64_t start, uint64_t end) {
    if (end <= start) {
        return STATUS_OK;
    }
    if (m->nreserved >= PMM_MAX_RESERVED) {
        return STATUS_ERR_OVERFLOW;
    }
    m->reserved[m->nreserved++] = (PmmSpan){ start, end };
    return STATUS_OK;
}

/* Reserve a NUL-terminated string at pa (up to 4 KiB, conservatively 4 KiB if
 * unterminated). Strings outside the window lie above the tracked range. */
static StatusCode add_cstr(const DiscPhysView *v, PmmBootMap *m, uint64_t pa) {
    if (pa == 0) {
        return STATUS_OK;
    }
    for (uint64_t i = 0; i < PMM_PAGE; i++) {
        const uint8_t *c = disc_phys(v, pa + i, 1);
        if (!c || *c == 0) {
            return add_span(m, pa, pa + i + 1u);
        }
    }
    return add_span(m, pa, pa + PMM_PAGE);
}

static StatusCode parse_mb1(const DiscPhysView *v, uint64_t info, PmmBootMap *m) {
    const uint8_t *mbi = disc_phys(v, info, 88);
    if (!mbi) {
        return STATUS_ERR_ARG;
    }
    uint32_t flags = rd32(mbi);
    StatusCode rc = add_span(m, info, info + 120u);   /* fixed part of the info struct */
    if (rc == STATUS_OK && (flags & (1u << 2))) {
        rc = add_cstr(v, m, rd32(mbi + 16));          /* kernel command line */
    }
    if (rc == STATUS_OK && (flags & (1u << 3))) {
        uint32_t count = rd32(mbi + 20), addr = rd32(mbi + 24);
        if (count > PMM_MAX_RESERVED) {
            return STATUS_ERR_OVERFLOW;
        }
        const uint8_t *mods = disc_phys(v, addr, (uint64_t)count * 16u);
        if (count && !mods) {
            return STATUS_ERR_CORRUPT;
        }
        rc = add_span(m, addr, addr + (uint64_t)count * 16u);
        for (uint32_t i = 0; i < count && rc == STATUS_OK; i++) {
            rc = add_span(m, rd32(mods + i * 16u), rd32(mods + i * 16u + 4));
            if (rc == STATUS_OK) {
                rc = add_cstr(v, m, rd32(mods + i * 16u + 8));   /* module string */
            }
        }
    }
    if (rc == STATUS_OK && (flags & (1u << 5))) {     /* ELF section header table */
        uint64_t num = rd32(mbi + 28), size = rd32(mbi + 32), addr = rd32(mbi + 36);
        rc = add_span(m, addr, addr + num * size);
    }
    if (rc == STATUS_OK && (flags & (1u << 7))) {     /* BIOS drive structures */
        uint64_t len = rd32(mbi + 52), addr = rd32(mbi + 56);
        rc = add_span(m, addr, addr + len);
    }
    if (rc == STATUS_OK && (flags & (1u << 9))) {
        rc = add_cstr(v, m, rd32(mbi + 64));          /* boot loader name */
    }
    if (rc == STATUS_OK && (flags & (1u << 10)) && rd32(mbi + 68)) {
        rc = add_span(m, rd32(mbi + 68), rd32(mbi + 68) + 20u);   /* APM table */
    }
    if (rc == STATUS_OK && (flags & (1u << 11))) {    /* VBE control and mode info */
        uint64_t ctl = rd32(mbi + 72), mode = rd32(mbi + 76);
        rc = ctl ? add_span(m, ctl, ctl + 512u) : STATUS_OK;
        if (rc == STATUS_OK && mode) {
            rc = add_span(m, mode, mode + 256u);
        }
    }
    if (rc != STATUS_OK) {
        return rc;
    }
    if (!(flags & (1u << 6))) {
        return STATUS_ERR_CORRUPT;   /* no memory map: refuse to guess */
    }
    uint32_t len = rd32(mbi + 44), addr = rd32(mbi + 48);
    const uint8_t *mm = disc_phys(v, addr, len);
    if (!mm || len == 0) {
        return STATUS_ERR_CORRUPT;
    }
    rc = add_span(m, addr, addr + len);
    /* Entries: u32 size (excluding itself), u64 base, u64 length, u32 type. */
    for (uint32_t off = 0; rc == STATUS_OK && off + 4u <= len;) {
        uint32_t size = rd32(mm + off);
        if (size < 20u || size > len - off - 4u) {
            return STATUS_ERR_CORRUPT;
        }
        rc = add_region(m, rd64(mm + off + 4), rd64(mm + off + 12), rd32(mm + off + 20));
        off += size + 4u;
    }
    return rc;
}

static StatusCode parse_mb2(const DiscPhysView *v, uint64_t info, PmmBootMap *m) {
    const uint8_t *head = disc_phys(v, info, 8);
    uint32_t total = head ? rd32(head) : 0;
    const uint8_t *mb = (total >= 16u && total <= MB2_MAX_INFO) ? disc_phys(v, info, total) : NULL;
    if (!mb) {
        return STATUS_ERR_ARG;
    }
    StatusCode rc = add_span(m, info, info + total);
    bool have_map = false;
    for (uint32_t off = 8; rc == STATUS_OK && off + 8u <= total;) {
        uint32_t type = rd32(mb + off), size = rd32(mb + off + 4);
        if (type == 0) {
            break;
        }
        if (size < 8u || size > total - off) {
            return STATUS_ERR_CORRUPT;
        }
        const uint8_t *t = mb + off;
        if (type == 3 && size >= 16u) {
            rc = add_span(m, rd32(t + 8), rd32(t + 12));
        } else if (type == 6 && size >= 16u) {
            uint32_t esz = rd32(t + 8);
            if (esz < 24u || (esz & 7u) != 0) {
                return STATUS_ERR_CORRUPT;
            }
            have_map = true;
            for (uint32_t e = 16; rc == STATUS_OK && e + esz <= size; e += esz) {
                rc = add_region(m, rd64(t + e), rd64(t + e + 8), rd32(t + e + 16));
            }
        }
        off += (size + 7u) & ~7u;
    }
    if (rc == STATUS_OK && !have_map) {
        return STATUS_ERR_CORRUPT;
    }
    return rc;
}

StatusCode pmm_parse_multiboot(const DiscPhysView *v, uint64_t magic, uint64_t info,
                               PmmBootMap *out) {
    if (!v || !out) {
        return STATUS_ERR_ARG;
    }
    out->nregions = 0;
    out->nreserved = 0;
    if (magic == MB1_MAGIC) {
        return parse_mb1(v, info, out);
    }
    if (magic == MB2_MAGIC) {
        return parse_mb2(v, info, out);
    }
    return STATUS_ERR_ARG;
}
