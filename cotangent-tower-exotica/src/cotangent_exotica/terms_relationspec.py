from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True, slots=True)
class RelationSpec:
    lhs: int
    rhs: int
    weight: int = 1

    def __post_init__(self) -> None:
        for field_name, val in (("lhs", self.lhs), ("rhs", self.rhs), ("weight", self.weight)):
            if isinstance(val, bool) or not isinstance(val, int):
                raise TypeError(f"{field_name} must be int, got {type(val).__name__}")
        if self.lhs < 0 or self.rhs < 0:
            raise ValueError("generator indices must be non-negative")
        if self.weight not in (0, 1):
            raise ValueError("weight in F_2 must be 0 or 1")
