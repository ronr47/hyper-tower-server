#!/usr/bin/env python3
from __future__ import annotations

import pytest
from uta_cat_lab import classify_associator_locus
from uta_kn_tower import StasheffUTATower
from uta_lab import (
    UTAAlgebra,
    Vec2,
    certify_and_falsify,
    certify_uta2,
    certify_uta3,
    run_adversarial_suite,
)


def _model_star_p2(u: Vec2, v: Vec2) -> Vec2:
    return Vec2((u.x * v.y).shift(-2), ((u.x * v.y) + (u.y * v.x)).shift(-2))


def test_uta1_axioms_and_adversarial_falsification() -> None:
    alg = UTAAlgebra(p=2, tau=3, delta=1, r=1, op_fn=_model_star_p2, name="F2((t))^2_SkewUTA")
    cert = certify_and_falsify(alg, max_v=3)
    adv = run_adversarial_suite()
    assert cert["axiom_failures"] == 0
    assert adv["differential_oracle_mismatches"] == 0
    assert adv["conjecture_F1_killed"] is True
    assert adv["conjecture_F2_killed_at_mod_t3"] is True


def test_uta2_and_uta3_homotopy_coherence() -> None:
    u2 = certify_uta2(max_v=2)
    u3 = certify_uta3(max_v=2)
    assert u2["cell2_axiom_failures"] == 0
    assert u2["nonzero_pentagon_obstructions"] == 900
    assert u3["cell3_axiom_failures"] == 0


def test_associator_defect_locus_exact_counts() -> None:
    alg = UTAAlgebra(p=2, tau=3, delta=1, r=1, op_fn=_model_star_p2)
    locus = classify_associator_locus(alg, min_v=1, max_v=2, sample_limit=1)
    assert locus["locus_counts"] == {
        "defined_equal": 506,
        "domain_mismatch": 608,
        "defined_unequal": 310,
        "both_undefined": 2672,
    }


def test_stasheff_tower_char2_parity_collapse_and_char3_ignition() -> None:
    r2 = StasheffUTATower(p=2, tau2=3, delta2=1).verify_tower(max_arity=6)
    by_n2 = {row["n"]: row for row in r2["arities"]}
    for n in range(2, 7):
        assert by_n2[n]["basis_tuples_fired"] == (n + 1) * (2 ** n)
    assert by_n2[3]["nonzero_cells"] == 20
    assert by_n2[4]["nonzero_cells"] == 0
    assert by_n2[5]["nonzero_cells"] == 126
    assert by_n2[6]["nonzero_cells"] == 0

    r3 = StasheffUTATower(p=3, tau2=3, delta2=1).verify_tower(max_arity=5)
    by_n3 = {row["n"]: row for row in r3["arities"]}
    for n in (2, 3, 4, 5):
        assert by_n3[n]["basis_tuples_fired"] == (n + 1) * (2 ** n)
        assert by_n3[n]["uc_failures"] == 0
        assert by_n3[n]["ms_failures"] == 0
    assert by_n3[3]["nonzero_cells"] == 20
    assert by_n3[4]["nonzero_cells"] == 0
    assert by_n3[5]["nonzero_cells"] == 108  # 126 - 18 quenched by +/-3 == 0 (mod 3)

    r5 = StasheffUTATower(p=5, tau2=3, delta2=1).verify_tower(max_arity=5)
    by_n5 = {row["n"]: row for row in r5["arities"]}
    assert by_n5[4]["nonzero_cells"] == 0
    assert by_n5[5]["nonzero_cells"] == 126  # Full Z-support survives for p >= 5


def test_sub_affine_threshold_deformation_preserves_parity_invariance() -> None:
    r_def = StasheffUTATower(p=2, tau2=3, delta2=1, sub_affine_shift=1).verify_tower(max_arity=5)
    by_n = {row["n"]: row for row in r_def["arities"]}
    for n in (2, 3, 4, 5):
        assert by_n[n]["uc_failures"] == 0
    assert by_n[2]["ms_failures"] == 0
    assert by_n[3]["ms_failures"] == 6  # boundary shell scale-activation when tau_3=4 < 5
    assert by_n[3]["nonzero_cells"] == 20
    assert by_n[4]["nonzero_cells"] == 0
    assert by_n[5]["nonzero_cells"] == 126


def test_slack2_deformation_ignites_nonzero_even_arity() -> None:
    r_s2 = StasheffUTATower(p=2, tau2=3, delta2=2).verify_tower(max_arity=5)
    by_n = {row["n"]: row for row in r_s2["arities"]}
    for n in (2, 3, 4, 5):
        assert by_n[n]["uc_failures"] == 0
        assert by_n[n]["ms_failures"] == 0
    assert by_n[4]["nonzero_cells"] > 0
    assert by_n[4]["first_nonzero_witness"] is not None
