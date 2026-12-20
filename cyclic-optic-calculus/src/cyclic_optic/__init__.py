"""Cyclic non-associative optic calculus package."""

from .terms import Channel, ResAtom, ResLoop, ResSeq, CyclicOptic, StringDiagram
from .rewrite import RewriteTrace, rewrite_step, normalize_residual
from .canonical import canonical_form, canonical_diagram_key
from .evaluator import IntervalBound, evaluate_exact_score, enclose_float_metric
from .invariants import (
    absorption_rank_v1,
    absorption_rank_v2,
    check_non_interference_v1,
    check_non_interference_v2,
)
from .errors import OpticError, HorizonExceededError, NonInterferenceViolationError

__all__ = [
    "Channel",
    "ResAtom",
    "ResLoop",
    "ResSeq",
    "CyclicOptic",
    "StringDiagram",
    "RewriteTrace",
    "rewrite_step",
    "normalize_residual",
    "canonical_form",
    "canonical_diagram_key",
    "IntervalBound",
    "evaluate_exact_score",
    "enclose_float_metric",
    "absorption_rank_v1",
    "absorption_rank_v2",
    "check_non_interference_v1",
    "check_non_interference_v2",
    "OpticError",
    "HorizonExceededError",
    "NonInterferenceViolationError",
]
