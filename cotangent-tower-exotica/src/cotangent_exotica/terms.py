from dataclasses import dataclass
from .errors import ValidationError


@dataclass(frozen=True)
class RelationSpec:
    prime: int
    generators: int
    relations: tuple[tuple[int, int], ...]
    nilpotency: int

    def validate(self) -> None:
        if self.prime < 2:
            raise ValidationError("prime must be >= 2")
        if not (1 <= self.generators <= 5):
            raise ValidationError("generators must be in 1..=5 for exhaustive bound")
        if self.nilpotency < 2:
            raise ValidationError("nilpotency must be >= 2")
        for u, v in self.relations:
            if not (0 <= u < self.generators and 0 <= v < self.generators):
                raise ValidationError("relation edge out of generator bounds")


@dataclass(frozen=True)
class CarrierTerm:
    spec: RelationSpec
    cycle_count: int
    obstruction_mod_p: int
    liftable: bool
