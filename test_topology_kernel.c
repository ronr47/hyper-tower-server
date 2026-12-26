#include "topology_kernel.h"

#include <assert.h>
#include <stdio.h>

static void test_spec_validation_and_edges(void) {
    TopoSpec bad_prime = { .prime = 1u, .generators = 3u, .nilpotency = 2u, .edge_mask = 0u };
    assert(topo_validate_spec(&bad_prime) == TOPO_ERR_BOUNDS);

    TopoSpec bad_gen = { .prime = 5u, .generators = 6u, .nilpotency = 2u, .edge_mask = 0u };
    assert(topo_validate_spec(&bad_gen) == TOPO_ERR_BOUNDS);

    assert(topo_validate_spec(NULL) == TOPO_ERR_INVALID_ARG);

    uint32_t mask = 0u;
    assert(topo_add_edge(3u, 0u, 1u, &mask) == TOPO_OK);
    assert(topo_add_edge(3u, 1u, 2u, &mask) == TOPO_OK);
    assert(topo_add_edge(3u, 2u, 1u, &mask) == TOPO_OK);
    assert(topo_add_edge(3u, 3u, 0u, &mask) == TOPO_ERR_BOUNDS);
    assert(topo_add_edge(3u, 0u, 1u, NULL) == TOPO_ERR_INVALID_ARG);
}

static void test_obstruction_counts(void) {
    uint32_t mask = 0u;
    assert(topo_add_edge(3u, 0u, 1u, &mask) == TOPO_OK);
    assert(topo_add_edge(3u, 1u, 2u, &mask) == TOPO_OK);
    assert(topo_add_edge(3u, 2u, 1u, &mask) == TOPO_OK);

    TopoSpec spec = {
        .prime = 5u,
        .generators = 3u,
        .nilpotency = 2u,
        .edge_mask = mask
    };
    TopoObstruction obs = {0};
    assert(topo_eval_obstruction(&spec, &obs) == TOPO_OK);
    assert(obs.cycle_count == 1u);
    assert(obs.obstruction_mod_p == 2u);
    assert(obs.liftable == 0u);
    assert(obs.reserved == 0u);

    /* Acyclic / non-reciprocal graph is liftable when obstruction_mod_p == 0 */
    TopoSpec acyclic = {
        .prime = 5u,
        .generators = 3u,
        .nilpotency = 2u,
        .edge_mask = 0u
    };
    assert(topo_add_edge(3u, 0u, 1u, &acyclic.edge_mask) == TOPO_OK);
    assert(topo_eval_obstruction(&acyclic, &obs) == TOPO_OK);
    assert(obs.cycle_count == 0u);
    assert(obs.obstruction_mod_p == 0u);
    assert(obs.liftable == 1u);
}

static void test_f2_and_truncation_bounds(void) {
    /* Characteristic-2 self-cancellation and masking */
    assert(f2_add(1u, 1u) == 0u);
    assert(f2_add(0u, 1u) == 1u);
    assert(f2_add(3u, 1u) == 0u); /* (3 ^ 1) & 1 == 0 */

    /* Commutativity and idempotence in F2 */
    assert(f2_mul(1u, 1u) == 1u);
    assert(f2_mul(1u, 0u) == 0u);
    assert(f2_mul(3u, 5u) == f2_mul(5u, 3u));

    /* Truncation: non-deriv yields 0; deriv > max_order yields 0; deriv <= max_order kept */
    assert(trunc_deriv_order(4u, 3u, 0u) == 0u);
    assert(trunc_deriv_order(4u, 3u, 1u) == 0u);
    assert(trunc_deriv_order(3u, 3u, 1u) == 3u);
    assert(trunc_deriv_order(2u, 3u, 1u) == 2u);
}

static void test_bounded_token_folding(void) {
    const uint32_t tokens[4] = { 1u, 3u, 5u, 2u }; /* parities: 1 ^ 1 ^ 1 ^ 0 = 1 */
    uint32_t acc = 0u;

    assert(topo_fold_tokens_bounded(tokens, 4u, 4u, &acc) == TOPO_OK);
    assert(acc == 1u);

    assert(topo_fold_tokens_bounded(tokens, 4u, 3u, &acc) == TOPO_ERR_BUDGET_EXCEEDED);
    assert(topo_fold_tokens_bounded(tokens, 4u, 0u, &acc) == TOPO_ERR_BOUNDS);
    assert(topo_fold_tokens_bounded(NULL, 4u, 4u, &acc) == TOPO_ERR_INVALID_ARG);
    assert(topo_fold_tokens_bounded(tokens, 4u, 4u, NULL) == TOPO_ERR_INVALID_ARG);
    assert(topo_fold_tokens_bounded(NULL, 0u, 1u, &acc) == TOPO_OK);
    assert(acc == 0u);
}

int main(void) {
    test_spec_validation_and_edges();
    test_obstruction_counts();
    test_f2_and_truncation_bounds();
    test_bounded_token_folding();
    printf("PASS: all topology_kernel C11 assertions succeeded\n");
    return 0;
}
