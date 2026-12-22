"""Non-Noetherian characteristic-2 syzygy-defect calculus."""

from .errors import SyzygyError, BudgetExceededError, InvalidTermError
from .terms import Term, ConstF2, Gen, Syz, AddF2, MulF2, Deriv, Trunc, RelationSpec
from .rewrite import step, normalize_steps
from .canonical import canonicalize, canonical_digest
from .evaluator import evaluate_f2, pushforward_deriv, bounded_complexity_interval
from .invariants import (
    Verdict,
    critic_combine,
    syzygy_defect_ast,
    syzygy_defect_eval,
)

__all__ = [
    "SyzygyError",
    "BudgetExceededError",
    "InvalidTermError",
    "Term",
    "ConstF2",
    "Gen",
    "Syz",
    "AddF2",
    "MulF2",
    "Deriv",
    "Trunc",
    "RelationSpec",
    "step",
    "normalize_steps",
    "canonicalize",
    "canonical_digest",
    "evaluate_f2",
    "pushforward_deriv",
    "bounded_complexity_interval",
    "Verdict",
    "critic_combine",
    "syzygy_defect_ast",
    "syzygy_defect_eval",
]
