/* ipc_cap.h — Stage 2: capability table with monotonic attenuation and a
 * single-producer / single-consumer IPC ring bound to an endpoint.
 *
 * Statically sized, no heap. Each CapSlot and IpcMsg occupies one 64-byte
 * cache line; ring head and tail sit on separate cache lines.
 *
 * Limits (deliberate, documented): revoking a slot does not revoke
 * capabilities already delegated from it (there is no derivation tree yet);
 * the ring is SPSC only.
 */
#ifndef MAAT_IPC_CAP_H
#define MAAT_IPC_CAP_H

#include "hw_spec.h"

#define IPC_OK          0
#define IPC_ERR_ARG    -1
#define IPC_ERR_PERM   -2
#define IPC_ERR_COH    -3
#define IPC_ERR_FULL   -4
#define IPC_ERR_EMPTY  -5
#define IPC_ERR_WX     -6
#define IPC_ERR_BUSY   -7   /* destination slot already holds a capability */

/* Capability rights bitmask */
#define CAP_RIGHT_READ    (1u << 0)
#define CAP_RIGHT_WRITE   (1u << 1)
#define CAP_RIGHT_EXEC    (1u << 2)
#define CAP_RIGHT_DMA     (1u << 3)
#define CAP_RIGHT_IPC_TX  (1u << 4)
#define CAP_RIGHT_IPC_RX  (1u << 5)
#define CAP_RIGHT_GRANT   (1u << 6)
#define CAP_RIGHTS_ALL    ((1u << 7) - 1u)

/* Memory-type lattice M3: UC is bottom, WB is top, WC/WT/WP are pairwise
 * incomparable atoms between them. A delegated grade must be <= its parent. */
typedef enum {
    COH_UC = 0,
    COH_WC = 1,
    COH_WT = 2,
    COH_WP = 3,
    COH_WB = 4
} CoherencyGrade;

typedef enum {
    CAP_TYPE_FREE   = 0,
    CAP_TYPE_MEMORY = 1,
    CAP_TYPE_IPC_EP = 2,
    CAP_TYPE_IRQ    = 3
} CapType;

typedef struct ALIGNED(64) {
    uint64_t badge;          /* Opaque holder identifier, stamped on sent messages */
    uint64_t base_addr;      /* Physical base (memory) or endpoint id (IPC) */
    uint64_t length;         /* 4 KiB frames (memory) or ring slots (IPC) */
    uint32_t rights;         /* CAP_RIGHT_* */
    uint16_t type;           /* CapType */
    uint8_t  coherency;      /* CoherencyGrade */
    uint8_t  generation;     /* Bumped on every install and revoke */
    uint8_t  reserved[32];
} CapSlot;
STATIC_ASSERT(sizeof(CapSlot) == 64, "CapSlot must occupy exactly one 64B cache line");

#define CAP_TABLE_SLOTS 64u
#define IPC_RING_SLOTS  64u  /* Must be a power of 2 */
STATIC_ASSERT((IPC_RING_SLOTS & (IPC_RING_SLOTS - 1u)) == 0, "IPC_RING_SLOTS must be power of 2");

typedef struct ALIGNED(64) {
    uint64_t badge;          /* Overwritten with the sender capability's badge */
    uint32_t opcode;
    uint32_t flags;
    uint64_t arg0;
    uint64_t arg1;
    uint64_t arg2;
    uint64_t cycle_stamp;    /* rdtscp at enqueue */
    uint64_t reserved;
} IpcMsg;
STATIC_ASSERT(sizeof(IpcMsg) == 64, "IpcMsg must occupy exactly one 64B cache line");

typedef struct ALIGNED(64) {
    ALIGNED(64) uint32_t head;        /* written by producer only */
    ALIGNED(64) uint32_t tail;        /* written by consumer only */
    ALIGNED(64) uint64_t endpoint_id; /* capabilities must name this endpoint */
    IpcMsg slots[IPC_RING_SLOTS];
} IpcRing;

typedef struct ALIGNED(64) {
    CapSlot slots[CAP_TABLE_SLOTS];
} CapTable;

int cap_init_table(CapTable *tbl);

/* Installs a root capability (boot-time authority only). Slot must be free. */
int cap_install_root(CapTable *tbl, uint32_t idx, CapType type, uint64_t base_addr,
                     uint64_t length, uint32_t rights, CoherencyGrade coh, uint64_t badge);

/* Derives a capability into an empty destination slot. Requires GRANT on the
 * source; child rights must be a subset and child coherency <= parent. */
int cap_delegate(const CapTable *src_tbl, uint32_t src_idx, CapTable *dst_tbl, uint32_t dst_idx,
                 uint32_t attenuated_rights, CoherencyGrade attenuated_coh, uint64_t new_badge);

int cap_revoke(CapTable *tbl, uint32_t idx);

/* Returns true if b <= a in the M3 lattice. */
bool coh_leq(uint8_t b, uint8_t a);

void ipc_ring_init(IpcRing *ring, uint64_t endpoint_id);
int  ipc_send(IpcRing *ring, const CapTable *tbl, uint32_t ep_cap_idx, const IpcMsg *msg);
int  ipc_recv(IpcRing *ring, const CapTable *tbl, uint32_t ep_cap_idx, IpcMsg *out_msg);

#endif /* MAAT_IPC_CAP_H */
