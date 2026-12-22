"""Exact AST definitions and relation specifications over F_2 for non-Noetherian syzygy towers."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Union

from .errors import InvalidTermError, ValidationError


def _check_nonneg_int(val: int, name: str) -> int:
    if isinstance(val, bool) or not isinstance(val, int) or val < 0:
        raise InvalidTermError(f"{name} must be a non-negative int, got {val!r}")
    return val


@dataclass(frozen=True)
class ConstF2:
    value: int

    def __post_init__(self) -> None:
        if isinstance(self.value, bool) or not isinstance(self.value, int):
            raise InvalidTermError(f"ConstF2 requires int 0 or 1, got {self.value!r}")
        object.__setattr__(self, "value", self.value & 1)


@dataclass(frozen=True)
class Gen:
    index: int

    def __post_init__(self) -> None:
        _check_nonneg_int(self.index, "Gen.index")


@dataclass(frozen=True)
class Syz:
    left_idx: int
    right_idx: int

    def __post_init__(self) -> None:
        _check_nonneg_int(self.left_idx, "Syz.left_idx")
        _check_nonneg_int(self.right_idx, "Syz.right_idx")


@dataclass(frozen=True)
class AddF2:
    left: "Term"
    right: "Term"


@dataclass(frozen=True)
class MulF2:
    left: "Term"
    right: "Term"


@dataclass(frozen=True)
class Deriv:
    body: "Term"
    order: int = 1

    def __post_init__(self) -> None:
        _check_nonneg_int(self.order, "Deriv.order")


@dataclass(frozen=True)
class Trunc:
    body: "Term"
    max_order: int

    def __post_init__(self) -> None:
        _check_nonneg_int(self.max_order, "Trunc.max_order")


@dataclass(frozen=True)
class RelationSpec:
    prime: int
    generators: int
    relations: tuple[tuple[int, int], ...]
    nilpotency: int

    def validate(self) -> None:
        _check_nonneg_int(self.prime, "RelationSpec.prime")
        _check_nonneg_int(self.generators, "RelationSpec.generators")
        _check_nonneg_int(self.nilpotency, "RelationSpec.nilpotency")
        if self.prime < 2:
            raise ValidationError(f"RelationSpec.prime must be >= 2, got {self.prime!r}")
        if self.generators < 1 or self.generators > 5:
            raise ValidationError(
                f"RelationSpec.generators must be in 1..=5, got {self.generators!r}"
            )
        for pair in self.relations:
            if not isinstance(pair, tuple) or len(pair) != 2:
                raise ValidationError(f"RelationSpec edge must be 2-tuple, got {pair!r}")
            u, v = pair
            if isinstance(u, bool) or not isinstance(u, int) or u < 0 or u >= self.generators:
                raise ValidationError(
                    f"RelationSpec source {u!r} out of bounds for generators={self.generators}"
                )
            if isinstance(v, bool) or not isinstance(v, int) or v < 0 or v >= self.generators:
                raise ValidationError(
                    f"RelationSpec target {v!r} out of bounds for generators={self.generators}"
                )


Term = Union[ConstF2, Gen, Syz, AddF2, MulF2, Deriv, Trunc]
