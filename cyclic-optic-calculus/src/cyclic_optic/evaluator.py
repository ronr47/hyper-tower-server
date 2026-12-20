"""Exact rational evaluation and interval-bounded float enclosure."""

from __future__ import annotations

from dataclasses import dataclass
from fractions import Fraction

from .terms import BOT_SYMBOL, ResAtom, ResLoop, ResSeq, ResTerm


@dataclass(frozen=True)
class IntervalBound:
    lower: Fraction
    upper: Fraction

    def __post_init__(self) -> None:
        if self.lower > self.upper:
            raise ValueError(f"Invalid interval: lower {self.lower} > upper {self.upper}")


def evaluate_exact_score(term: ResTerm) -> Fraction:
    """Compute an exact rational structural weight of a residual term."""
    if isinstance(term, ResAtom):
        return Fraction(0) if term.name == BOT_SYMBOL else Fraction(1)
    if isinstance(term, ResLoop):
        inner = evaluate_exact_score(term.body)
        return Fraction(term.step_index, 1) + inner
    assert isinstance(term, ResSeq)
    return evaluate_exact_score(term.left) + evaluate_exact_score(term.right)


def enclose_float_metric(value: float, half_width_num: int = 1, half_width_den: int = 1000) -> IntervalBound:
    """Enclose a float measurement in a certified rational interval [l, u]."""
    center = Fraction(str(value))
    radius = Fraction(half_width_num, half_width_den)
    return IntervalBound(lower=center - radius, upper=center + radius)
