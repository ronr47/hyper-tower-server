/*
 * topo_pinhole_consumer.c
 * External translation unit consuming topology_tui_engine.h and linking
 * against libtopology_tui.a to drive topo_step_batch_and_render and verify
 * node removal, free-slot reuse, dense compaction, slot/snapshot reads,
 * diagnostic rendering, arena resets, invalid command handling, and F_2
 * parity invariants.
 */

#include "topology_tui_engine.h"

#include <stdint.h>
#include <stddef.h>
#include <stdio.h>

static int assert_diag_line(
    const TopoArena *arena,
    TuiScreen *scr,
    uint32_t row,
    uint32_t col,
    TopoStatus st,
    const char *expected
) {
    tui_screen_init(scr, 4U, 80U);
    tui_render_diagnostic(arena, scr, row, col, st);

    for (size_t i = 0U; expected[i] != '\0'; ++i) {
        if (row >= scr->rows || col + i >= scr->cols) {
            return 1;
        }
        if (scr->cells[row][col + i].glyph != expected[i]) {
            return 2;
        }
    }
    return 0;
}

static int verify_batch_step_and_render(
    TopoArena *arena,
    TuiScreen *screen,
    TuiFrameBuffer *fb
) {
    topo_arena_init(arena);

    const TopoCommand batch[] = {
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1001ULL, .id_b = 0x1002ULL },
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1002ULL, .id_b = 0x1003ULL },
        { .kind = TOPO_CMD_ADD_EDGE,    .id_a = 0x1003ULL, .id_b = 0x1001ULL },
        { .kind = TOPO_CMD_REMOVE_NODE, .id_a = 0x1002ULL },
        { .kind = TOPO_CMD_COMPACT },
        { .kind = TOPO_CMD_TICK,        .deg_out = 4U }
    };

    TopoStatus last_st = TOPO_ERR_INVALID_CMD;
    size_t flushed = topo_step_batch_and_render(
        arena,
        batch,
        sizeof(batch) / sizeof(batch[0]),
        screen,
        fb,
        12U,
        76U,
        &last_st
    );

    if (last_st != TOPO_OK) return 10;
    if (arena->count != 2U || arena->tick != 9ULL) return 11;
    if (flushed != (size_t)(12U * (76U + 1U)) || fb->len != flushed) return 12;

    TopoSlot slot0;
    TopoSlot slot1;
    TopoSnapshot snap;
    if (topo_read_slot(arena, 0U, &slot0) != TOPO_OK) return 13;
    if (topo_read_slot(arena, 1U, &slot1) != TOPO_OK) return 14;
    if (topo_read_slot(arena, 2U, &slot0) != TOPO_ERR_BOUNDS) return 15;
    if (slot0.id != 0x1001ULL || slot1.id != 0x1003ULL) return 16;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 17;
    if (snap.tick != 9ULL || snap.count != 2U || snap.active_nodes != 2U ||
        snap.total_in_deg != 2U || snap.total_out_deg != 2U || snap.global_parity != 0U) {
        return 18;
    }

    return 0;
}

static int verify_invalid_cmd_stops_batch(
    TopoArena *arena,
    TuiScreen *screen,
    TuiFrameBuffer *fb
) {
    topo_arena_init(arena);

    const TopoCommand batch[] = {
        { .kind = TOPO_CMD_ADD_EDGE, .id_a = 0xB001ULL, .id_b = 0xB002ULL },
        { .kind = (TopoCmdKind)99U },
        { .kind = TOPO_CMD_ADD_EDGE, .id_a = 0xB003ULL, .id_b = 0xB004ULL },
        { .kind = TOPO_CMD_TICK,     .deg_out = 10U }
    };

    TopoStatus last_st = TOPO_OK;
    size_t flushed = topo_step_batch_and_render(
        arena,
        batch,
        sizeof(batch) / sizeof(batch[0]),
        screen,
        fb,
        12U,
        76U,
        &last_st
    );

    if (last_st != TOPO_ERR_INVALID_CMD) return 80;
    if (flushed != (size_t)(12U * (76U + 1U))) return 81;

    /* Only cmd 0 ran (tick == 1, 2 nodes); cmds 2 and 3 must not have executed. */
    TopoSnapshot snap;
    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 82;
    if (snap.tick != 1ULL || snap.count != 2U || snap.active_nodes != 2U ||
        snap.total_in_deg != 1U || snap.total_out_deg != 1U || snap.global_parity != 0U) {
        return 83;
    }
    if (topo_find_index(arena, 0xB003ULL) != TOPO_MAX_NODES) return 84;

    return 0;
}

static int verify_arena_reset_behavior(TopoArena *arena) {
    TopoSlot slot_chk;
    TopoSnapshot snap;

    if (topo_arena_reset(NULL, true) != TOPO_ERR_INVALID_ID) return 60;
    if (topo_arena_reset(NULL, false) != TOPO_ERR_INVALID_ID) return 61;

    if (topo_upsert_node(arena, 0xE001ULL, 1U, 2U, 1U) != TOPO_OK) return 62;
    arena->tick = 17ULL;

    if (topo_arena_reset(arena, true) != TOPO_OK) return 63;
    if (arena->count != 0U || arena->tick != 17ULL) return 64;
    if (topo_read_slot(arena, 0U, &slot_chk) != TOPO_ERR_BOUNDS) return 65;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 66;
    if (snap.tick != 17ULL || snap.count != 0U || snap.active_nodes != 0U ||
        snap.total_in_deg != 0U || snap.total_out_deg != 0U || snap.global_parity != 0U) {
        return 67;
    }

    if (topo_upsert_node(arena, 0xE002ULL, 0U, 1U, 1U) != TOPO_OK) return 68;
    if (topo_arena_reset(arena, false) != TOPO_OK) return 69;
    if (arena->count != 0U || arena->tick != 0ULL) return 70;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 71;
    if (snap.tick != 0ULL || snap.count != 0U || snap.active_nodes != 0U ||
        snap.global_parity != 0U) {
        return 72;
    }

    return 0;
}

static int verify_diagnostic_parity_transitions(TopoArena *arena, TuiScreen *diag_scr) {
    topo_arena_init(arena);

    if (topo_upsert_node(arena, 0xC001ULL, 0U, 0U, 1U) != TOPO_OK) return 50;
    arena->tick = 1ULL;
    if (assert_diag_line(arena, diag_scr, 1U, 2U, TOPO_OK, "DIAG CNT:  1 ACT:  1 TICK:1 F2:1 ST:0") != 0) {
        return 51;
    }

    if (topo_upsert_node(arena, 0xC002ULL, 0U, 0U, 1U) != TOPO_OK) return 52;
    arena->tick = 2ULL;
    if (assert_diag_line(arena, diag_scr, 1U, 2U, TOPO_OK, "DIAG CNT:  2 ACT:  2 TICK:2 F2:0 ST:0") != 0) {
        return 53;
    }

    if (topo_remove_node(arena, 0xC002ULL) != TOPO_OK) return 54;
    arena->tick = 3ULL;
    if (assert_diag_line(arena, diag_scr, 1U, 2U, TOPO_OK, "DIAG CNT:  2 ACT:  1 TICK:3 F2:1 ST:0") != 0) {
        return 55;
    }

    if (topo_upsert_node(arena, 0xC002ULL, 0U, 0U, 1U) != TOPO_OK) return 56;
    arena->tick = 4ULL;
    if (assert_diag_line(arena, diag_scr, 1U, 2U, TOPO_OK, "DIAG CNT:  2 ACT:  2 TICK:4 F2:0 ST:0") != 0) {
        return 57;
    }

    return 0;
}

static int verify_removal_and_reuse(TopoArena *arena) {
    TopoSlot slot_chk;
    TopoSnapshot snap;
    topo_arena_init(arena);

    if (topo_upsert_node(NULL, 1ULL, 0U, 0U, 0U) != TOPO_ERR_INVALID_ID) return 20;
    if (topo_upsert_node(arena, 0ULL, 0U, 0U, 0U) != TOPO_ERR_INVALID_ID) return 21;
    if (topo_remove_node(arena, 0x9999ULL) != TOPO_ERR_NOT_FOUND) return 22;
    if (topo_read_slot(NULL, 0U, &slot_chk) != TOPO_ERR_INVALID_ID) return 23;
    if (topo_snapshot_summary(NULL, &snap) != TOPO_ERR_INVALID_ID) return 24;

    if (topo_upsert_node(arena, 0xA001ULL, 1U, 0U, 1U) != TOPO_OK) return 25;
    if (topo_upsert_node(arena, 0xA002ULL, 0U, 1U, 1U) != TOPO_OK) return 26;
    if (topo_upsert_node(arena, 0xA003ULL, 1U, 1U, 0U) != TOPO_OK) return 27;

    if (topo_remove_node(arena, 0xA002ULL) != TOPO_OK) return 28;
    if (topo_read_slot(arena, 1U, &slot_chk) != TOPO_OK) return 29;
    if (slot_chk.active != 0U || slot_chk.id != 0ULL) return 30;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 31;
    if (snap.count != 3U || snap.active_nodes != 2U || snap.global_parity != 1U) return 32;

    if (topo_upsert_node(arena, 0xA004ULL, 0U, 2U, 1U) != TOPO_OK) return 33;
    if (topo_find_index(arena, 0xA004ULL) != 1U || arena->count != 3U) return 34;
    if (topo_read_slot(arena, 1U, &slot_chk) != TOPO_OK) return 35;
    if (slot_chk.id != 0xA004ULL || slot_chk.active != 1U || slot_chk.deg_out != 2U) return 36;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 37;
    if (snap.count != 3U || snap.active_nodes != 3U || snap.total_out_deg != 3U ||
        snap.global_parity != 0U) {
        return 38;
    }

    if (topo_remove_node(arena, 0xA001ULL) != TOPO_OK) return 39;
    if (topo_compact_arena(arena) != 2U || arena->count != 2U) return 40;

    if (topo_read_slot(arena, 0U, &slot_chk) != TOPO_OK || slot_chk.id != 0xA004ULL) return 41;
    if (topo_read_slot(arena, 1U, &slot_chk) != TOPO_OK || slot_chk.id != 0xA003ULL) return 42;
    if (topo_read_slot(arena, 2U, &slot_chk) != TOPO_ERR_BOUNDS) return 43;

    if (topo_snapshot_summary(arena, &snap) != TOPO_OK) return 44;
    if (snap.count != 2U || snap.active_nodes != 2U || snap.total_out_deg != 3U ||
        snap.global_parity != 1U) {
        return 45;
    }

    return 0;
}

int main(void) {
    static TopoArena arena;
    static TuiScreen screen;
    static TuiScreen diag_screen;
    static TuiFrameBuffer frame_buf;

    int rc = verify_batch_step_and_render(&arena, &screen, &frame_buf);
    if (rc != 0) {
        fprintf(stderr, "batch step and render failed: rc=%d\n", rc);
        return rc;
    }

    rc = verify_diagnostic_parity_transitions(&arena, &diag_screen);
    if (rc != 0) {
        fprintf(stderr, "diagnostic parity transition verification failed: rc=%d\n", rc);
        return rc;
    }

    rc = verify_removal_and_reuse(&arena);
    if (rc != 0) {
        fprintf(stderr, "removal and reuse failed: rc=%d\n", rc);
        return rc;
    }

    rc = verify_arena_reset_behavior(&arena);
    if (rc != 0) {
        fprintf(stderr, "arena reset verification failed: rc=%d\n", rc);
        return rc;
    }

    rc = verify_invalid_cmd_stops_batch(&arena, &screen, &frame_buf);
    if (rc != 0) {
        fprintf(stderr, "invalid cmd batch stop verification failed: rc=%d\n", rc);
        return rc;
    }

    return 0;
}
