/*
 * topology_tui_engine.c
 * External-linkage implementation of the zero-allocation algebraic topology
 * arena, command/tick execution loop, slot/snapshot inspection helpers,
 * single-pass TUI renderer, and verification harness.
 */

#include "topology_tui_engine.h"

#include <stdio.h>
#include <string.h>

void topo_arena_init(TopoArena *arena) {
    if (arena == NULL) {
        return;
    }
    memset(arena, 0, sizeof(*arena));
}

TopoStatus topo_arena_reset(TopoArena *arena, bool preserve_tick) {
    if (arena == NULL) {
        return TOPO_ERR_INVALID_ID;
    }
    uint64_t saved_tick = preserve_tick ? arena->tick : 0ULL;
    memset(arena->slots, 0, sizeof(arena->slots));
    arena->count = 0U;
    arena->tick = saved_tick;
    return TOPO_OK;
}

uint32_t topo_find_index(const TopoArena *arena, uint64_t id) {
    if (arena == NULL || id == 0U) {
        return TOPO_MAX_NODES;
    }
    for (uint32_t i = 0U; i < arena->count; ++i) {
        if (arena->slots[i].active != 0U && arena->slots[i].id == id) {
            return i;
        }
    }
    return TOPO_MAX_NODES;
}

static uint32_t topo_find_free_slot(const TopoArena *arena) {
    for (uint32_t i = 0U; i < arena->count; ++i) {
        if (arena->slots[i].active == 0U) {
            return i;
        }
    }
    return TOPO_MAX_NODES;
}

TopoStatus topo_upsert_node(
    TopoArena *arena,
    uint64_t id,
    uint32_t deg_in,
    uint32_t deg_out,
    uint32_t parity
) {
    if (arena == NULL || id == 0U) {
        return TOPO_ERR_INVALID_ID;
    }

    uint32_t idx = topo_find_index(arena, id);
    uint32_t norm_parity = parity & 1U;

    if (idx < arena->count) {
        TopoSlot *s = &arena->slots[idx];
        s->deg_in  = s->deg_in + deg_in;
        s->deg_out = s->deg_out + deg_out;
        s->parity  = (s->parity ^ norm_parity) & 1U;
        return TOPO_OK;
    }

    uint32_t free_idx = topo_find_free_slot(arena);
    if (free_idx < arena->count) {
        TopoSlot *slot = &arena->slots[free_idx];
        memset(slot, 0, sizeof(*slot));
        slot->id      = id;
        slot->deg_in  = deg_in;
        slot->deg_out = deg_out;
        slot->parity  = norm_parity;
        slot->active  = 1U;
        return TOPO_OK;
    }

    if (arena->count >= TOPO_MAX_NODES) {
        return TOPO_ERR_CAPACITY;
    }

    TopoSlot *slot = &arena->slots[arena->count];
    memset(slot, 0, sizeof(*slot));
    slot->id      = id;
    slot->deg_in  = deg_in;
    slot->deg_out = deg_out;
    slot->parity  = norm_parity;
    slot->active  = 1U;
    arena->count += 1U;
    return TOPO_OK;
}

TopoStatus topo_remove_node(TopoArena *arena, uint64_t id) {
    if (arena == NULL || id == 0U) {
        return TOPO_ERR_INVALID_ID;
    }

    uint32_t idx = topo_find_index(arena, id);
    if (idx >= arena->count) {
        return TOPO_ERR_NOT_FOUND;
    }

    memset(&arena->slots[idx], 0, sizeof(arena->slots[idx]));
    return TOPO_OK;
}

uint32_t topo_compact_arena(TopoArena *arena) {
    if (arena == NULL) {
        return 0U;
    }

    uint32_t write_idx = 0U;
    for (uint32_t read_idx = 0U; read_idx < arena->count && read_idx < TOPO_MAX_NODES; ++read_idx) {
        if (arena->slots[read_idx].active != 0U) {
            if (write_idx != read_idx) {
                arena->slots[write_idx] = arena->slots[read_idx];
                memset(&arena->slots[read_idx], 0, sizeof(arena->slots[read_idx]));
            }
            write_idx += 1U;
        }
    }

    for (uint32_t tail = write_idx; tail < TOPO_MAX_NODES; ++tail) {
        memset(&arena->slots[tail], 0, sizeof(arena->slots[tail]));
    }

    arena->count = write_idx;
    return write_idx;
}

TopoStatus topo_add_edge(TopoArena *arena, uint64_t src_id, uint64_t dst_id) {
    if (arena == NULL || src_id == 0U || dst_id == 0U) {
        return TOPO_ERR_INVALID_ID;
    }

    TopoStatus st = topo_upsert_node(arena, src_id, 0U, 0U, 0U);
    if (st != TOPO_OK) {
        return st;
    }
    st = topo_upsert_node(arena, dst_id, 0U, 0U, 0U);
    if (st != TOPO_OK) {
        return st;
    }

    uint32_t s_idx = topo_find_index(arena, src_id);
    uint32_t d_idx = topo_find_index(arena, dst_id);
    if (s_idx >= arena->count || d_idx >= arena->count) {
        return TOPO_ERR_BOUNDS;
    }

    arena->slots[s_idx].deg_out += 1U;
    arena->slots[s_idx].parity = (arena->slots[s_idx].parity ^ 1U) & 1U;

    arena->slots[d_idx].deg_in += 1U;
    arena->slots[d_idx].parity = (arena->slots[d_idx].parity ^ 1U) & 1U;
    return TOPO_OK;
}

TopoStatus topo_apply_command(TopoArena *arena, const TopoCommand *cmd) {
    if (arena == NULL || cmd == NULL) {
        return TOPO_ERR_INVALID_CMD;
    }

    TopoStatus st = TOPO_OK;
    switch (cmd->kind) {
        case TOPO_CMD_NOP:
            st = TOPO_OK;
            break;
        case TOPO_CMD_UPSERT_NODE:
            st = topo_upsert_node(arena, cmd->id_a, cmd->deg_in, cmd->deg_out, cmd->parity);
            break;
        case TOPO_CMD_ADD_EDGE:
            st = topo_add_edge(arena, cmd->id_a, cmd->id_b);
            break;
        case TOPO_CMD_REMOVE_NODE:
            st = topo_remove_node(arena, cmd->id_a);
            break;
        case TOPO_CMD_COMPACT:
            (void)topo_compact_arena(arena);
            st = TOPO_OK;
            break;
        case TOPO_CMD_TICK:
            arena->tick += (cmd->deg_out > 0U) ? (uint64_t)cmd->deg_out : 1ULL;
            return TOPO_OK;
        case TOPO_CMD_RESET: {
            bool keep_tick = (cmd->parity != 0U);
            st = topo_arena_reset(arena, keep_tick);
            if (st != TOPO_OK) {
                return st;
            }
            arena->tick += 1ULL;
            return TOPO_OK;
        }
        default:
            return TOPO_ERR_INVALID_CMD;
    }

    arena->tick += 1ULL;
    return st;
}

size_t topo_step_batch_and_render(
    TopoArena *arena,
    const TopoCommand *cmds,
    size_t cmd_count,
    TuiScreen *scr,
    TuiFrameBuffer *fb,
    uint32_t rows,
    uint32_t cols,
    TopoStatus *out_last_status
) {
    TopoStatus last = TOPO_OK;
    if (arena == NULL || scr == NULL || fb == NULL) {
        if (out_last_status != NULL) {
            *out_last_status = TOPO_ERR_INVALID_CMD;
        }
        return 0U;
    }

    if (cmds != NULL) {
        for (size_t i = 0U; i < cmd_count; ++i) {
            last = topo_apply_command(arena, &cmds[i]);
            if (last != TOPO_OK) {
                break;
            }
        }
    }

    tui_render_topology_ext(arena, scr, rows, cols, last);
    size_t flushed = tui_pack_and_flush_stdout(scr, fb);

    if (out_last_status != NULL) {
        *out_last_status = last;
    }
    return flushed;
}

void topo_summarize(
    const TopoArena *arena,
    uint32_t *out_active,
    uint32_t *out_total_out_deg,
    uint32_t *out_global_parity
) {
    uint32_t active = 0U;
    uint32_t edges = 0U;
    uint32_t parity = 0U;

    if (arena != NULL) {
        for (uint32_t i = 0U; i < arena->count; ++i) {
            const TopoSlot *s = &arena->slots[i];
            if (s->active != 0U) {
                active += 1U;
                edges += s->deg_out;
                parity = (parity ^ (s->parity & 1U)) & 1U;
            }
        }
    }

    if (out_active != NULL) {
        *out_active = active;
    }
    if (out_total_out_deg != NULL) {
        *out_total_out_deg = edges;
    }
    if (out_global_parity != NULL) {
        *out_global_parity = parity;
    }
}

TopoStatus topo_read_slot(const TopoArena *arena, uint32_t slot_index, TopoSlot *out_slot) {
    if (arena == NULL || out_slot == NULL) {
        return TOPO_ERR_INVALID_ID;
    }
    if (slot_index >= arena->count || slot_index >= TOPO_MAX_NODES) {
        return TOPO_ERR_BOUNDS;
    }
    *out_slot = arena->slots[slot_index];
    return TOPO_OK;
}

TopoStatus topo_snapshot_summary(const TopoArena *arena, TopoSnapshot *out_snapshot) {
    if (arena == NULL || out_snapshot == NULL) {
        return TOPO_ERR_INVALID_ID;
    }
    if (arena->count > TOPO_MAX_NODES) {
        return TOPO_ERR_BOUNDS;
    }

    uint32_t active = 0U;
    uint32_t in_deg = 0U;
    uint32_t out_deg = 0U;
    uint32_t parity = 0U;

    for (uint32_t i = 0U; i < arena->count; ++i) {
        const TopoSlot *s = &arena->slots[i];
        if (s->active != 0U) {
            active += 1U;
            in_deg += s->deg_in;
            out_deg += s->deg_out;
            parity = (parity ^ (s->parity & 1U)) & 1U;
        }
    }

    out_snapshot->tick = arena->tick;
    out_snapshot->count = arena->count;
    out_snapshot->active_nodes = active;
    out_snapshot->total_in_deg = in_deg;
    out_snapshot->total_out_deg = out_deg;
    out_snapshot->global_parity = parity;
    return TOPO_OK;
}

void tui_screen_init(TuiScreen *scr, uint32_t rows, uint32_t cols) {
    if (scr == NULL) {
        return;
    }
    memset(scr, 0, sizeof(*scr));
    scr->rows = (rows > TUI_MAX_ROWS) ? TUI_MAX_ROWS : rows;
    scr->cols = (cols > TUI_MAX_COLS) ? TUI_MAX_COLS : cols;
    for (uint32_t r = 0U; r < scr->rows; ++r) {
        for (uint32_t c = 0U; c < scr->cols; ++c) {
            scr->cells[r][c].glyph = ' ';
        }
    }
}

void tui_put_str(TuiScreen *scr, uint32_t row, uint32_t col, const char *text) {
    if (scr == NULL || row >= scr->rows || col >= scr->cols || text == NULL) {
        return;
    }
    uint32_t c = col;
    for (size_t i = 0U; text[i] != '\0' && c < scr->cols; ++i, ++c) {
        scr->cells[row][c].glyph = text[i];
    }
}

void tui_render_diagnostic(
    const TopoArena *arena,
    TuiScreen *scr,
    uint32_t row,
    uint32_t col,
    TopoStatus last_status
) {
    if (arena == NULL || scr == NULL || row >= scr->rows || col >= scr->cols) {
        return;
    }

    TopoSnapshot snap;
    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) {
        memset(&snap, 0, sizeof(snap));
    }

    char diag[TUI_MAX_COLS + 1U];
    snprintf(
        diag,
        sizeof(diag),
        "DIAG CNT:%3u ACT:%3u TICK:%llu F2:%u ST:%u",
        snap.count,
        snap.active_nodes,
        (unsigned long long)snap.tick,
        snap.global_parity,
        (unsigned int)last_status
    );
    tui_put_str(scr, row, col, diag);
}

void tui_render_topology_ext(
    const TopoArena *arena,
    TuiScreen *scr,
    uint32_t rows,
    uint32_t cols,
    TopoStatus last_status
) {
    if (arena == NULL || scr == NULL) {
        return;
    }

    tui_screen_init(scr, rows, cols);
    if (scr->rows == 0U || scr->cols == 0U) {
        return;
    }

    TopoSnapshot snap;
    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) {
        memset(&snap, 0, sizeof(snap));
    }

    char header[TUI_MAX_COLS + 1U];
    snprintf(
        header,
        sizeof(header),
        "TOPO ARENA | NODES:%3u/%3u | EDGES:%4u | F2_PARITY:%u | ST:%u",
        snap.active_nodes,
        TOPO_MAX_NODES,
        snap.total_out_deg,
        snap.global_parity,
        (unsigned int)last_status
    );
    tui_put_str(scr, 0U, 0U, header);

    if (scr->rows > 1U) {
        char rule[TUI_MAX_COLS + 1U];
        uint32_t rlen = (scr->cols < 72U) ? scr->cols : 72U;
        for (uint32_t c = 0U; c < rlen; ++c) {
            rule[c] = '-';
        }
        rule[rlen] = '\0';
        tui_put_str(scr, 1U, 0U, rule);
    }

    if (scr->rows > 2U) {
        tui_put_str(scr, 2U, 0U, "SLOT  ID                 IN_DEG    OUT_DEG   F2_PARITY");
    }

    uint32_t max_rows_for_slots = (scr->rows > 4U) ? (scr->rows - 4U) : 0U;
    uint32_t shown = 0U;
    for (uint32_t i = 0U; i < arena->count && shown < max_rows_for_slots; ++i) {
        const TopoSlot *s = &arena->slots[i];
        if (s->active == 0U) {
            continue;
        }
        char row_buf[TUI_MAX_COLS + 1U];
        snprintf(
            row_buf,
            sizeof(row_buf),
            "%04u  0x%016llx  %8u  %9u  %9u",
            i,
            (unsigned long long)s->id,
            s->deg_in,
            s->deg_out,
            s->parity & 1U
        );
        tui_put_str(scr, 3U + shown, 0U, row_buf);
        shown += 1U;
    }

    if (scr->rows > 3U) {
        char footer[TUI_MAX_COLS + 1U];
        snprintf(
            footer,
            sizeof(footer),
            "MODE:STATIC_ARENA | ALLOCS:0 | ALIGN:64B | TICK:%llu | GRID:%ux%u",
            (unsigned long long)snap.tick,
            scr->rows,
            scr->cols
        );
        tui_put_str(scr, scr->rows - 1U, 0U, footer);
    }
}

size_t tui_pack_and_flush_stdout(const TuiScreen *scr, TuiFrameBuffer *fb) {
    if (scr == NULL || fb == NULL) {
        return 0U;
    }

    memset(fb, 0, sizeof(*fb));
    size_t pos = 0U;
    for (uint32_t r = 0U; r < scr->rows; ++r) {
        for (uint32_t c = 0U; c < scr->cols; ++c) {
            if (pos + 2U >= TUI_FRAME_CAP) {
                break;
            }
            fb->buf[pos++] = scr->cells[r][c].glyph;
        }
        if (pos + 2U >= TUI_FRAME_CAP) {
            break;
        }
        fb->buf[pos++] = '\n';
    }
    fb->buf[pos] = '\0';
    fb->len = pos;
    if (fb->len > 0U) {
        fwrite(fb->buf, 1U, fb->len, stdout);
    }
    return fb->len;
}

#ifndef TOPO_TUI_NO_MAIN
static bool test_invalid_cmd_halts_execution(void) {
    TopoArena arena;
    TopoSnapshot snap;
    TuiScreen scr;
    TuiFrameBuffer fb;
    TopoStatus last_st = TOPO_OK;

    topo_arena_init(&arena);

    const TopoCommand bad_cmd = { .kind = (TopoCmdKind)88U };
    if (topo_apply_command(&arena, &bad_cmd) != TOPO_ERR_INVALID_CMD) {
        return false;
    }
    if (arena.tick != 0ULL || arena.count != 0U) {
        return false;
    }

    const TopoCommand batch[] = {
        { .kind = TOPO_CMD_ADD_EDGE, .id_a = 0x3001ULL, .id_b = 0x3002ULL },
        { .kind = (TopoCmdKind)88U },
        { .kind = TOPO_CMD_ADD_EDGE, .id_a = 0x3003ULL, .id_b = 0x3004ULL },
        { .kind = TOPO_CMD_TICK,     .deg_out = 5U }
    };

    size_t flushed = topo_step_batch_and_render(
        &arena,
        batch,
        sizeof(batch) / sizeof(batch[0]),
        &scr,
        &fb,
        12U,
        76U,
        &last_st
    );

    if (last_st != TOPO_ERR_INVALID_CMD) {
        return false;
    }
    if (flushed != (size_t)(12U * (76U + 1U))) {
        return false;
    }
    if (topo_snapshot_summary(&arena, &snap) != TOPO_OK) {
        return false;
    }
    if (snap.tick != 1ULL || snap.count != 2U || snap.active_nodes != 2U ||
        snap.total_in_deg != 1U || snap.total_out_deg != 1U || snap.global_parity != 0U) {
        return false;
    }
    if (topo_find_index(&arena, 0x3003ULL) != TOPO_MAX_NODES) {
        return false;
    }
    return true;
}

static bool test_cmd_reset_in_batch(void) {
    TopoArena arena;
    TopoSnapshot snap;
    topo_arena_init(&arena);

    const TopoCommand batch[] = {
        { .kind = TOPO_CMD_ADD_EDGE, .id_a = 0x2001ULL, .id_b = 0x2002ULL },
        { .kind = TOPO_CMD_TICK,     .deg_out = 4U },
        { .kind = TOPO_CMD_RESET,    .parity = 1U },
        { .kind = TOPO_CMD_RESET,    .parity = 0U }
    };

    for (size_t i = 0U; i < sizeof(batch) / sizeof(batch[0]); ++i) {
        if (topo_apply_command(&arena, &batch[i]) != TOPO_OK) {
            return false;
        }
    }

    if (topo_snapshot_summary(&arena, &snap) != TOPO_OK) {
        return false;
    }
    if (snap.count != 0U || snap.active_nodes != 0U || snap.tick != 1ULL || snap.global_parity != 0U) {
        return false;
    }
    return true;
}

static bool test_arena_reset_modes(void) {
    TopoArena arena;
    TopoSnapshot snap;
    topo_arena_init(&arena);

    if (topo_arena_reset(NULL, true) != TOPO_ERR_INVALID_ID) return false;
    if (topo_add_edge(&arena, 0x1001ULL, 0x1002ULL) != TOPO_OK) return false;
    arena.tick = 11ULL;

    if (topo_arena_reset(&arena, true) != TOPO_OK) return false;
    if (arena.count != 0U || arena.tick != 11ULL) return false;
    if (topo_snapshot_summary(&arena, &snap) != TOPO_OK) return false;
    if (snap.count != 0U || snap.active_nodes != 0U || snap.tick != 11ULL || snap.global_parity != 0U) {
        return false;
    }

    if (topo_arena_reset(&arena, false) != TOPO_OK) return false;
    if (arena.count != 0U || arena.tick != 0ULL) return false;
    return true;
}

static bool test_diagnostic_renderer(void) {
    TopoArena arena;
    TuiScreen scr;
    topo_arena_init(&arena);
    tui_screen_init(&scr, 4U, 80U);

    if (topo_add_edge(&arena, 0x1001ULL, 0x1002ULL) != TOPO_OK) return false;
    arena.tick = 5ULL;

    tui_render_diagnostic(&arena, &scr, 1U, 0U, TOPO_OK);

    const char *expected = "DIAG CNT:  2 ACT:  2 TICK:5 F2:0 ST:0";
    for (size_t i = 0U; expected[i] != '\0'; ++i) {
        if (scr.cells[1U][i].glyph != expected[i]) {
            return false;
        }
    }
    return true;
}

static bool test_slot_read_and_snapshot(void) {
    TopoArena arena;
    TopoSlot slot_copy;
    TopoSnapshot snap;
    topo_arena_init(&arena);

    if (topo_read_slot(&arena, 0U, &slot_copy) != TOPO_ERR_BOUNDS) return false;
    if (topo_read_slot(NULL, 0U, &slot_copy) != TOPO_ERR_INVALID_ID) return false;
    if (topo_snapshot_summary(NULL, &snap) != TOPO_ERR_INVALID_ID) return false;

    if (topo_add_edge(&arena, 0x1001ULL, 0x1002ULL) != TOPO_OK) return false;
    if (topo_add_edge(&arena, 0x1002ULL, 0x1003ULL) != TOPO_OK) return false;
    if (topo_add_edge(&arena, 0x1003ULL, 0x1001ULL) != TOPO_OK) return false;

    if (topo_read_slot(&arena, 1U, &slot_copy) != TOPO_OK) return false;
    if (slot_copy.id != 0x1002ULL || slot_copy.deg_in != 1U || slot_copy.deg_out != 1U || slot_copy.active != 1U) {
        return false;
    }

    if (topo_snapshot_summary(&arena, &snap) != TOPO_OK) return false;
    if (snap.count != 3U || snap.active_nodes != 3U || snap.total_in_deg != 3U ||
        snap.total_out_deg != 3U || snap.global_parity != 0U) {
        return false;
    }
    return true;
}

static bool test_step_batch_loop(void) {
    TopoArena arena;
    TuiScreen screen;
    TuiFrameBuffer fb;
    TopoStatus last_st = TOPO_ERR_INVALID_CMD;
    topo_arena_init(&arena);

    const TopoCommand batch[] = {
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1001ULL, .id_b = 0x1002ULL },
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1002ULL, .id_b = 0x1003ULL },
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1003ULL, .id_b = 0x1001ULL },
        { .kind = TOPO_CMD_REMOVE_NODE, .id_a = 0x1002ULL },
        { .kind = TOPO_CMD_COMPACT },
        { .kind = TOPO_CMD_TICK,        .deg_out = 4U }
    };

    size_t flushed = topo_step_batch_and_render(
        &arena,
        batch,
        sizeof(batch) / sizeof(batch[0]),
        &screen,
        &fb,
        12U,
        76U,
        &last_st
    );

    if (last_st != TOPO_OK) return false;
    if (arena.count != 2U || arena.tick != 9ULL) return false;
    if (flushed != (size_t)(12U * (76U + 1U))) return false;

    uint32_t active = 0U, edges = 0U, parity = 0U;
    topo_summarize(&arena, &active, &edges, &parity);
    if (active != 2U || edges != 2U) return false;
    return true;
}

int main(void) {
    if (!test_invalid_cmd_halts_execution()) {
        return 9;
    }
    if (!test_cmd_reset_in_batch()) {
        return 10;
    }
    if (!test_arena_reset_modes()) {
        return 11;
    }
    if (!test_diagnostic_renderer()) {
        return 12;
    }
    if (!test_slot_read_and_snapshot()) {
        return 13;
    }
    if (!test_step_batch_loop()) {
        return 14;
    }
    return 0;
}
#endif /* TOPO_TUI_NO_MAIN */
