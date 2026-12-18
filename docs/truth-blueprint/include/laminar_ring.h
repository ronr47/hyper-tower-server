#ifndef LAMINAR_RING_H
#define LAMINAR_RING_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define LINUM_TRUTH_OK 0x42

/* Pin-hole contract: SPSC lock-free ring, power-of-two capacity. */
struct laminar_ring {
    _Alignas(64) _Atomic uint64_t write_cursor;
    _Alignas(64) _Atomic uint64_t read_cursor;
    uint64_t capacity_minus_one;
    size_t   slot_stride;
    uint8_t *slots_base;
};

static inline bool ring_push(
    struct laminar_ring *ring,
    const void *payload_bytes,
    size_t payload_length
) {
    if (payload_length > ring->slot_stride) {
        return false;
    }

    uint64_t write_index = atomic_load_explicit(&ring->write_cursor, memory_order_relaxed);
    uint64_t read_index  = atomic_load_explicit(&ring->read_cursor, memory_order_acquire);
    uint64_t capacity    = ring->capacity_minus_one + 1;

    if ((write_index - read_index) >= capacity) {
        return false;
    }

    uint64_t slot_index  = write_index & ring->capacity_minus_one;
    uint8_t *target_slot = ring->slots_base + (slot_index * ring->slot_stride);

    memcpy(target_slot, payload_bytes, payload_length);
    atomic_store_explicit(&ring->write_cursor, write_index + 1, memory_order_release);
    return true;
}

#endif /* LAMINAR_RING_H */
