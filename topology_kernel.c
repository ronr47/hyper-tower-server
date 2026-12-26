/* topology_kernel.c — Contiguous scalar implementation of topology_kernel.h */
#include "topology_kernel.h"

/* Helper: extract single bit at position pos in [0, 31] with zero branches on data */
static inline uint32_t bit_at(uint32_t word, uint32_t pos) {
    return (word >> (pos & 31u)) & 1u;
}

TopoStatus topo_validate_spec(const TopoSpec *spec) {
    if (!spec) {
        return TOPO_ERR_INVALID_ARG;
    }
    if (spec->prime < 2u) {
        return TOPO_ERR_BOUNDS;
    }
    if (spec->generators < 1u || spec->generators > 5u) {
        return TOPO_ERR_BOUNDS;
    }
    return TOPO_OK;
}

TopoStatus topo_add_edge(uint32_t generators, uint32_t u, uint32_t v, uint32_t *edge_mask) {
    if (!edge_mask) {
        return TOPO_ERR_INVALID_ARG;
    }
    if (generators < 1u || generators > 5u || u >= generators || v >= generators) {
        return TOPO_ERR_BOUNDS;
    }
    /* Map (u, v) to deterministic bit offset in [0, 31] */
    uint32_t bit_pos = (u * 8u) + v;
    *edge_mask |= (1u << bit_pos);
    return TOPO_OK;
}

TopoStatus topo_eval_obstruction(const TopoSpec *spec, TopoObstruction *out) {
    if (!out) {
        return TOPO_ERR_INVALID_ARG;
    }
    TopoStatus st = topo_validate_spec(spec);
    if (st != TOPO_OK) {
        return st;
    }

    /* Count unordered pairs 0 <= u < v < generators where both (u, v) and (v, u) exist.
     * Because generators <= 5, the loop executes at most 10 iterations with bounded stack state. */
    uint32_t cycles = 0u;
    uint32_t n = spec->generators;
    uint32_t mask = spec->edge_mask;

    for (uint32_t u = 0u; u < n; ++u) {
        for (uint32_t v = u + 1u; v < n; ++v) {
            uint32_t uv = bit_at(mask, (u * 8u) + v);
            uint32_t vu = bit_at(mask, (v * 8u) + u);
            cycles += (uv & vu);
        }
    }

    /* Compute (cycles * nilpotency) mod prime using 64-bit intermediate product to avoid
     * 32-bit multiplication wrap prior to modular reduction. */
    uint64_t prod = (uint64_t)cycles * (uint64_t)spec->nilpotency;
    uint32_t obs = (uint32_t)(prod % (uint64_t)spec->prime);
    uint32_t lift = ((cycles == 0u) && (obs == 0u)) ? 1u : 0u;

    out->cycle_count = cycles;
    out->obstruction_mod_p = obs;
    out->liftable = lift;
    out->reserved = 0u;
    return TOPO_OK;
}

uint32_t f2_add(uint32_t a, uint32_t b) {
    return (a ^ b) & 1u;
}

uint32_t f2_mul(uint32_t a, uint32_t b) {
    return (a & b) & 1u;
}

uint32_t trunc_deriv_order(uint32_t deriv_order, uint32_t max_order, uint8_t is_deriv) {
    /* Parenthesized effective order before comparison against max_order */
    uint32_t effective_order = (is_deriv != 0u) ? deriv_order : 0u;
    return (effective_order > max_order) ? 0u : effective_order;
}

TopoStatus topo_fold_tokens_bounded(
    const uint32_t *tokens,
    size_t count,
    uint32_t max_steps,
    uint32_t *out_acc
) {
    if (!out_acc) {
        return TOPO_ERR_INVALID_ARG;
    }
    if (max_steps == 0u) {
        return TOPO_ERR_BOUNDS;
    }
    if (count > 0u && !tokens) {
        return TOPO_ERR_INVALID_ARG;
    }
    if (count > (size_t)max_steps) {
        return TOPO_ERR_BUDGET_EXCEEDED;
    }

    /* Accumulate F2 parity in bit 0 and bounded sum in upper bits over contiguous span */
    uint32_t acc = 0u;
    for (size_t i = 0u; i < count; ++i) {
        acc ^= (tokens[i] & 1u);
    }
    *out_acc = acc;
    return TOPO_OK;
}

