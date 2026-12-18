/*
 * topology_tui_engine.h
 * Pinhole interface, fixed-capacity arena layout, free-slot reuse/compaction,
 * deterministic step/command loop, snapshot query helpers, and single-pass
 * TUI cell-buffer contract for the algebraic topology engine.
 */

#ifndef TOPOLOGY_TUI_ENGINE_H
#define TOPOLOGY_TUI_ENGINE_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

#define TOPO_MAX_NODES  256U
#define TUI_MAX_ROWS    32U
#define TUI_MAX_COLS    100U
#define CACHELINE_BYTES 64U
#define TUI_FRAME_CAP   ((TUI_MAX_ROWS * (TUI_MAX_COLS + 1U)) + 1U)

typedef enum {
    TOPO_OK = 0,
    TOPO_ERR_CAPACITY = 1,
    TOPO_ERR_INVALID_ID = 2,
    TOPO_ERR_BOUNDS = 3,
    TOPO_ERR_NOT_FOUND = 4,
    TOPO_ERR_INVALID_CMD = 5
} TopoStatus;

typedef enum {
    TOPO_CMD_NOP = 0,
    TOPO_CMD_UPSERT_NODE = 1,
    TOPO_CMD_ADD_EDGE = 2,
    TOPO_CMD_REMOVE_NODE = 3,
    TOPO_CMD_COMPACT = 4,
    TOPO_CMD_TICK = 5,
    TOPO_CMD_RESET = 6
} TopoCmdKind;

typedef struct {
    TopoCmdKind kind;
    uint64_t    id_a;
    uint64_t    id_b;
    uint32_t    deg_in;
    uint32_t    deg_out;
    uint32_t    parity;
} TopoCommand;

typedef struct {
    _Alignas(CACHELINE_BYTES) uint64_t id;
    uint32_t deg_in;
    uint32_t deg_out;
    uint32_t parity;
    uint32_t active;
    uint8_t  reserved[40];
} TopoSlot;

_Static_assert(sizeof(TopoSlot) == CACHELINE_BYTES, "TopoSlot must match 64-byte cache line");

typedef struct {
    TopoSlot slots[TOPO_MAX_NODES];
    uint32_t count;
    uint64_t tick;
} TopoArena;

typedef struct {
    uint64_t tick;
    uint32_t count;
    uint32_t active_nodes;
    uint32_t total_in_deg;
    uint32_t total_out_deg;
    uint32_t global_parity;
} TopoSnapshot;

typedef struct {
    char glyph;
} TuiCell;

typedef struct {
    TuiCell  cells[TUI_MAX_ROWS][TUI_MAX_COLS];
    uint32_t rows;
    uint32_t cols;
} TuiScreen;

typedef struct {
    char   buf[TUI_FRAME_CAP];
    size_t len;
} TuiFrameBuffer;

void topo_arena_init(TopoArena *arena);
TopoStatus topo_arena_reset(TopoArena *arena, bool preserve_tick);
uint32_t topo_find_index(const TopoArena *arena, uint64_t id);
TopoStatus topo_upsert_node(
    TopoArena *arena,
    uint64_t id,
    uint32_t deg_in,
    uint32_t deg_out,
    uint32_t parity
);
TopoStatus topo_remove_node(TopoArena *arena, uint64_t id);
uint32_t topo_compact_arena(TopoArena *arena);
TopoStatus topo_add_edge(TopoArena *arena, uint64_t src_id, uint64_t dst_id);
TopoStatus topo_apply_command(TopoArena *arena, const TopoCommand *cmd);
size_t topo_step_batch_and_render(
    TopoArena *arena,
    const TopoCommand *cmds,
    size_t cmd_count,
    TuiScreen *scr,
    TuiFrameBuffer *fb,
    uint32_t rows,
    uint32_t cols,
    TopoStatus *out_last_status
);
void topo_summarize(
    const TopoArena *arena,
    uint32_t *out_active,
    uint32_t *out_total_out_deg,
    uint32_t *out_global_parity
);
TopoStatus topo_read_slot(const TopoArena *arena, uint32_t slot_index, TopoSlot *out_slot);
TopoStatus topo_snapshot_summary(const TopoArena *arena, TopoSnapshot *out_snapshot);

void tui_screen_init(TuiScreen *scr, uint32_t rows, uint32_t cols);
void tui_put_str(TuiScreen *scr, uint32_t row, uint32_t col, const char *text);
void tui_render_diagnostic(
    const TopoArena *arena,
    TuiScreen *scr,
    uint32_t row,
    uint32_t col,
    TopoStatus last_status
);
void tui_render_topology_ext(
    const TopoArena *arena,
    TuiScreen *scr,
    uint32_t rows,
    uint32_t cols,
    TopoStatus last_status
);
size_t tui_pack_and_flush_stdout(const TuiScreen *scr, TuiFrameBuffer *fb);

#ifdef __cplusplus
}
#endif

#endif /* TOPOLOGY_TUI_ENGINE_H */
