/* ipc_cap.c — Freestanding capability enforcement and SPSC IPC ring */
#include "ipc_cap.h"

static void slot_clear(CapSlot *s) {
    uint8_t gen = s->generation;
    uint8_t *p = (uint8_t *)s;
    for (size_t i = 0; i < sizeof(*s); i++) {
        p[i] = 0;
    }
    s->generation = gen;
}

bool coh_leq(uint8_t b, uint8_t a) {
    if (a > COH_WB || b > COH_WB) {
        return false;
    }
    return b == a || b == COH_UC || a == COH_WB;
}

int cap_init_table(CapTable *tbl) {
    if (!tbl) {
        return IPC_ERR_ARG;
    }
    for (size_t i = 0; i < CAP_TABLE_SLOTS; i++) {
        tbl->slots[i].generation = 0;
        slot_clear(&tbl->slots[i]);
    }
    barrier_sfence();
    return IPC_OK;
}

static int check_memory_policy(CapType type, uint32_t rights, uint8_t coh) {
    if (type != CAP_TYPE_MEMORY) {
        return IPC_OK;
    }
    if ((rights & CAP_RIGHT_WRITE) && (rights & CAP_RIGHT_EXEC)) {
        return IPC_ERR_WX;
    }
    /* Device-visible (DMA) memory must be uncached or write-combining */
    if ((rights & CAP_RIGHT_DMA) && coh != COH_UC && coh != COH_WC) {
        return IPC_ERR_COH;
    }
    return IPC_OK;
}

int cap_install_root(CapTable *tbl, uint32_t idx, CapType type, uint64_t base_addr,
                     uint64_t length, uint32_t rights, CoherencyGrade coh, uint64_t badge) {
    if (!tbl || idx >= CAP_TABLE_SLOTS || type == CAP_TYPE_FREE || type > CAP_TYPE_IRQ ||
        (rights & ~CAP_RIGHTS_ALL) != 0 || (unsigned)coh > COH_WB) {
        return IPC_ERR_ARG;
    }
    CapSlot *s = &tbl->slots[idx];
    if (s->type != CAP_TYPE_FREE) {
        return IPC_ERR_BUSY;
    }
    int rc = check_memory_policy(type, rights, (uint8_t)coh);
    if (rc != IPC_OK) {
        return rc;
    }
    s->badge = badge;
    s->base_addr = base_addr;
    s->length = length;
    s->rights = rights;
    s->coherency = (uint8_t)coh;
    s->generation = (uint8_t)(s->generation + 1u);
    barrier_sfence();
    s->type = (uint16_t)type; /* published last */
    return IPC_OK;
}

int cap_delegate(const CapTable *src_tbl, uint32_t src_idx, CapTable *dst_tbl, uint32_t dst_idx,
                 uint32_t attenuated_rights, CoherencyGrade attenuated_coh, uint64_t new_badge) {
    if (!src_tbl || !dst_tbl || src_idx >= CAP_TABLE_SLOTS || dst_idx >= CAP_TABLE_SLOTS ||
        (attenuated_rights & ~CAP_RIGHTS_ALL) != 0 || (unsigned)attenuated_coh > COH_WB) {
        return IPC_ERR_ARG;
    }
    const CapSlot *src = &src_tbl->slots[src_idx];
    if (src->type == CAP_TYPE_FREE || (src->rights & CAP_RIGHT_GRANT) == 0) {
        return IPC_ERR_PERM;
    }
    if ((attenuated_rights & ~src->rights) != 0) {
        return IPC_ERR_PERM; /* rights may only shrink */
    }
    if (!coh_leq((uint8_t)attenuated_coh, src->coherency)) {
        return IPC_ERR_COH;  /* coherency may only move down the lattice */
    }
    int rc = check_memory_policy((CapType)src->type, attenuated_rights, (uint8_t)attenuated_coh);
    if (rc != IPC_OK) {
        return rc;
    }

    CapSlot *dst = &dst_tbl->slots[dst_idx];
    if (dst == src) {
        return IPC_ERR_ARG;
    }
    if (dst->type != CAP_TYPE_FREE) {
        return IPC_ERR_BUSY; /* never silently replace an existing capability */
    }
    dst->badge      = new_badge;
    dst->base_addr  = src->base_addr;
    dst->length     = src->length;
    dst->rights     = attenuated_rights;
    dst->coherency  = (uint8_t)attenuated_coh;
    dst->generation = (uint8_t)(dst->generation + 1u);
    barrier_sfence();
    dst->type       = src->type; /* published last */
    return IPC_OK;
}

int cap_revoke(CapTable *tbl, uint32_t idx) {
    if (!tbl || idx >= CAP_TABLE_SLOTS) {
        return IPC_ERR_ARG;
    }
    CapSlot *s = &tbl->slots[idx];
    s->type = CAP_TYPE_FREE; /* unpublish first */
    barrier_mfence();
    slot_clear(s);
    s->generation = (uint8_t)(s->generation + 1u);
    barrier_mfence();
    return IPC_OK;
}

void ipc_ring_init(IpcRing *ring, uint64_t endpoint_id) {
    if (!ring) {
        return;
    }
    __atomic_store_n(&ring->head, 0u, __ATOMIC_RELAXED);
    __atomic_store_n(&ring->tail, 0u, __ATOMIC_RELAXED);
    ring->endpoint_id = endpoint_id;
    __atomic_thread_fence(__ATOMIC_SEQ_CST);
}

static int check_endpoint(const IpcRing *ring, const CapSlot *cap, uint32_t right) {
    if (cap->type != CAP_TYPE_IPC_EP || (cap->rights & right) == 0) {
        return IPC_ERR_PERM;
    }
    if (cap->base_addr != ring->endpoint_id) {
        return IPC_ERR_PERM; /* capability names a different endpoint */
    }
    return IPC_OK;
}

int ipc_send(IpcRing *ring, const CapTable *tbl, uint32_t ep_cap_idx, const IpcMsg *msg) {
    if (!ring || !tbl || !msg || ep_cap_idx >= CAP_TABLE_SLOTS) {
        return IPC_ERR_ARG;
    }
    const CapSlot *cap = &tbl->slots[ep_cap_idx];
    int rc = check_endpoint(ring, cap, CAP_RIGHT_IPC_TX);
    if (rc != IPC_OK) {
        return rc;
    }

    uint32_t head = __atomic_load_n(&ring->head, __ATOMIC_RELAXED);
    uint32_t tail = __atomic_load_n(&ring->tail, __ATOMIC_ACQUIRE);
    if ((uint32_t)(head - tail) >= IPC_RING_SLOTS) {
        return IPC_ERR_FULL;
    }

    IpcMsg *dst = &ring->slots[head & (IPC_RING_SLOTS - 1u)];
    *dst = *msg;
    dst->badge = cap->badge; /* kernel-enforced sender identity */
    dst->cycle_stamp = rdtscp_cycles(NULL);

    __atomic_store_n(&ring->head, head + 1u, __ATOMIC_RELEASE);
    return IPC_OK;
}

int ipc_recv(IpcRing *ring, const CapTable *tbl, uint32_t ep_cap_idx, IpcMsg *out_msg) {
    if (!ring || !tbl || !out_msg || ep_cap_idx >= CAP_TABLE_SLOTS) {
        return IPC_ERR_ARG;
    }
    const CapSlot *cap = &tbl->slots[ep_cap_idx];
    int rc = check_endpoint(ring, cap, CAP_RIGHT_IPC_RX);
    if (rc != IPC_OK) {
        return rc;
    }

    uint32_t tail = __atomic_load_n(&ring->tail, __ATOMIC_RELAXED);
    uint32_t head = __atomic_load_n(&ring->head, __ATOMIC_ACQUIRE);
    if (tail == head) {
        return IPC_ERR_EMPTY;
    }

    *out_msg = ring->slots[tail & (IPC_RING_SLOTS - 1u)];
    __atomic_store_n(&ring->tail, tail + 1u, __ATOMIC_RELEASE);
    return IPC_OK;
}
