/* vmm_wx.c — 4 KiB page mapper with W^X enforced in the leaf. See vmm_wx.h. */
#include "vmm_wx.h"

#define PAGE_4K        4096ULL
#define ENTRIES        512u
#define PA_LIMIT       (1ULL << 52)

static uint64_t *table_at(const VmmSpace *s, uint64_t pa) {
    return (uint64_t *)(uintptr_t)(s->hhdm + pa);
}

static bool canonical(uint64_t va) {
    uint64_t top = va >> 47;
    return top == 0 || top == 0x1FFFFu;
}

static unsigned idx(uint64_t va, unsigned level) {   /* level 3 = PML4 .. 0 = PT */
    return (unsigned)((va >> (12u + 9u * level)) & 0x1FFu);
}

static void flush(const VmmSpace *s, uint64_t va) {
    if (s->flush) {
        s->flush(va);
    }
}

static bool table_empty(const uint64_t *t) {
    for (unsigned i = 0; i < ENTRIES; i++) {
        if (t[i] & VMM_PTE_P) {
            return false;
        }
    }
    return true;
}

static bool args_ok(const VmmSpace *s, uint64_t va) {
    return s && s->pml4_pa && (s->pml4_pa & (PAGE_4K - 1u)) == 0 && canonical(va) &&
           (va & (PAGE_4K - 1u)) == 0;
}

StatusCode vmm_map_4k(const VmmSpace *s, uint64_t va, uint64_t pa, uint32_t prot) {
    if (!args_ok(s, va) || (pa & (PAGE_4K - 1u)) != 0 || pa >= PA_LIMIT ||
        (prot & ~(VMM_PROT_W | VMM_PROT_X | VMM_PROT_USER | VMM_PROT_UC)) != 0) {
        return STATUS_ERR_ARG;
    }
    bool want_w = (prot & VMM_PROT_W) != 0;
    bool want_x = (prot & VMM_PROT_X) != 0;
    bool want_u = (prot & VMM_PROT_USER) != 0;
    if ((want_w && want_x) || (want_x && (prot & VMM_PROT_UC))) {
        return STATUS_ERR_PERM;
    }

    /* Walk PML4 -> PDPT -> PD, creating owned tables as needed. */
    uint64_t *slot[3] = { NULL, NULL, NULL };   /* entries pointing to created tables */
    uint64_t created[3] = { 0, 0, 0 };
    unsigned ncreated = 0;
    uint64_t *t = table_at(s, s->pml4_pa);
    StatusCode rc = STATUS_OK;

    for (unsigned level = 3; level >= 1; level--) {
        uint64_t *e = &t[idx(va, level)];
        if (*e & VMM_PTE_P) {
            if (*e & VMM_PTE_PS) {
                rc = STATUS_ERR_MAP;          /* huge page in the way: never split */
                break;
            }
            if ((want_x && (*e & VMM_PTE_NX)) || (want_w && !(*e & VMM_PTE_RW)) ||
                (want_u && !(*e & VMM_PTE_US))) {
                rc = STATUS_ERR_PERM;         /* would need widening a shared entry */
                break;
            }
        } else {
            uint64_t npa = s->alloc ? s->alloc(s->ctx) : 0;
            if (npa == 0 || (npa & (PAGE_4K - 1u)) != 0 || npa >= PA_LIMIT) {
                if (npa != 0 && s->free) {
                    s->free(s->ctx, npa);
                }
                rc = STATUS_ERR_NOMEM;
                break;
            }
            uint64_t *nt = table_at(s, npa);
            for (unsigned i = 0; i < ENTRIES; i++) {
                nt[i] = 0;
            }
            *e = npa | VMM_PTE_P | VMM_PTE_RW | VMM_PTE_OWNED | (want_u ? VMM_PTE_US : 0);
            slot[ncreated] = e;
            created[ncreated] = npa;
            ncreated++;
        }
        t = table_at(s, *e & VMM_ADDR_MASK);
    }

    if (rc == STATUS_OK) {
        uint64_t *leaf = &t[idx(va, 0)];
        if (*leaf & VMM_PTE_P) {
            rc = STATUS_ERR_MAP;              /* never replace a live mapping */
        } else {
            *leaf = pa | VMM_PTE_P | (want_w ? VMM_PTE_RW : 0) | (want_u ? VMM_PTE_US : 0) |
                    ((prot & VMM_PROT_UC) ? (VMM_PTE_PCD | VMM_PTE_PWT) : 0) |
                    (want_x ? 0 : VMM_PTE_NX);
            flush(s, va);
            return STATUS_OK;
        }
    }

    /* Roll back tables created by this call, deepest first. */
    while (ncreated > 0) {
        ncreated--;
        *slot[ncreated] = 0;
        flush(s, va);
        if (s->free) {
            s->free(s->ctx, created[ncreated]);
        }
    }
    return rc;
}

StatusCode vmm_unmap_4k(const VmmSpace *s, uint64_t va, uint64_t *pa_out) {
    if (!args_ok(s, va)) {
        return STATUS_ERR_ARG;
    }
    uint64_t *entry[4];   /* entry[level] = entry used at that level */
    uint64_t *t = table_at(s, s->pml4_pa);
    for (int level = 3; level >= 0; level--) {
        uint64_t *e = &t[idx(va, (unsigned)level)];
        if (!(*e & VMM_PTE_P) || (level > 0 && (*e & VMM_PTE_PS))) {
            return STATUS_ERR_MAP;            /* not mapped, or not a 4 KiB leaf */
        }
        entry[level] = e;
        t = table_at(s, *e & VMM_ADDR_MASK);
    }
    uint64_t old = *entry[0];
    *entry[0] = 0;
    flush(s, va);
    if (pa_out) {
        *pa_out = old & VMM_ADDR_MASK;
    }

    /* Free owned tables that are now empty, PT upward. Clear and flush the
     * parent entry before freeing so no walk can reach a recycled frame. */
    for (int level = 1; level <= 3; level++) {
        uint64_t parent = *entry[level];
        uint64_t child_pa = parent & VMM_ADDR_MASK;
        if (!(parent & VMM_PTE_OWNED) || !table_empty(table_at(s, child_pa))) {
            break;
        }
        *entry[level] = 0;
        flush(s, va);
        if (s->free) {
            s->free(s->ctx, child_pa);
        }
    }
    return STATUS_OK;
}

StatusCode vmm_query(const VmmSpace *s, uint64_t va, VmmInfo *out) {
    if (!s || !s->pml4_pa || !out || !canonical(va)) {
        return STATUS_ERR_ARG;
    }
    bool w = true, x = true, u = true;
    uint64_t *t = table_at(s, s->pml4_pa);
    for (int level = 3; level >= 0; level--) {
        uint64_t e = t[idx(va, (unsigned)level)];
        if (!(e & VMM_PTE_P)) {
            return STATUS_ERR_MAP;
        }
        w = w && (e & VMM_PTE_RW);
        x = x && !(e & VMM_PTE_NX);
        u = u && (e & VMM_PTE_US);
        bool leaf = level == 0 || (e & VMM_PTE_PS);
        if (leaf) {
            if (level == 3) {
                return STATUS_ERR_CORRUPT;    /* PS is reserved in a PML4 entry */
            }
            uint64_t size = 1ULL << (12u + 9u * (unsigned)level);
            uint64_t base = e & VMM_ADDR_MASK & ~(size - 1u);
            out->pa = base | (va & (size - 1u));
            out->page_size = size;
            out->prot = (w ? VMM_PROT_W : 0) | (x ? VMM_PROT_X : 0) | (u ? VMM_PROT_USER : 0) |
                        ((e & VMM_PTE_PCD) ? VMM_PROT_UC : 0);
            return STATUS_OK;
        }
        t = table_at(s, e & VMM_ADDR_MASK);
    }
    return STATUS_ERR_CORRUPT;
}
