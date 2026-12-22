/* topology_kernel.h — Zero-allocation algebraic topology & F2 kernel */
#ifndef TOPOLOGY_KERNEL_H
#define TOPOLOGY_KERNEL_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Status codes passed across the pinhole boundary */
typedef enum TopoStatus {
    TOPO_OK = 0,
    TOPO_ERR_INVALID_ARG = 1,
    TOPO_ERR_BOUNDS = 2,
    TOPO_ERR_BUDGET_EXCEEDED = 3
} TopoStatus;

/* Flat 16-byte POD structure: prime, generators (1..5), nilpotency, flags, edge_mask */
typedef struct TopoSpec {
    uint32_t prime;      /* Must be >= 2 */
    uint32_t generators; /* Must be in [1, 5] */
    uint32_t nilpotency; /* Non-negative integer */
    uint32_t edge_mask;  /* Bit ((u & 7u) * 8u + (v & 7u)) == 1 => edge (u, v) */
} TopoSpec;

/* Flat 16-byte POD output structure */
typedef struct TopoObstruction {
    uint32_t cycle_count;
    uint32_t obstruction_mod_p;
    uint32_t liftable; /* 1 if cycle_count == 0 and obstruction_mod_p == 0, else 0 */
    uint32_t reserved;
} TopoObstruction;

/* Validates domain invariants of TopoSpec. Returns TOPO_OK if valid. */
TopoStatus topo_validate_spec(const TopoSpec *spec);

/* Adds directed edge (u, v) into *edge_mask after bounds check against generators. */
TopoStatus topo_add_edge(uint32_t generators, uint32_t u, uint32_t v, uint32_t *edge_mask);

/* Evaluates mutual-edge cycle count and modular obstruction (cycles * nilpotency) mod prime. */
TopoStatus topo_eval_obstruction(const TopoSpec *spec, TopoObstruction *out);

/* F2 field operations over {0, 1} */
uint32_t f2_add(uint32_t a, uint32_t b);
uint32_t f2_mul(uint32_t a, uint32_t b);

/* Truncation guard: returns 0 if deriv_order > max_order, else deriv_order. */
uint32_t trunc_deriv_order(uint32_t deriv_order, uint32_t max_order, uint8_t is_deriv);

/* Bounded step evaluator over a flat array of uint32_t tokens with step budget max_steps. */
TopoStatus topo_fold_tokens_bounded(
    const uint32_t *tokens,
    size_t count,
    uint32_t max_steps,
    uint32_t *out_acc
);

#ifdef __cplusplus
}
#endif

#endif /* TOPOLOGY_KERNEL_H */
