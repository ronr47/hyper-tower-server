#ifndef LINUM_ARENA_H
#define LINUM_ARENA_H

#include <stddef.h>
#include <stdint.h>

/* Pin-hole contract: contiguous slab allocation, O(1) reset, zero malloc. */
struct linum_arena {
    uint8_t *slab_base;
    size_t   slab_capacity;
    size_t   bump_offset;
};

static inline void *arena_take(struct linum_arena *arena, size_t bytes, size_t align) {
    if (align == 0 || (align & (align - 1)) != 0) {
        return NULL;
    }

    size_t base_addr = (size_t)(uintptr_t)(arena->slab_base + arena->bump_offset);
    size_t mask      = align - 1;
    size_t padding   = (align - (base_addr & mask)) & mask;

    if (padding > arena->slab_capacity - arena->bump_offset) {
        return NULL;
    }
    size_t aligned_offset = arena->bump_offset + padding;

    if (bytes > arena->slab_capacity - aligned_offset) {
        return NULL;
    }

    void *ptr          = arena->slab_base + aligned_offset;
    arena->bump_offset = aligned_offset + bytes;
    return ptr;
}

static inline void arena_reset(struct linum_arena *arena) {
    arena->bump_offset = 0;
}

#endif /* LINUM_ARENA_H */
