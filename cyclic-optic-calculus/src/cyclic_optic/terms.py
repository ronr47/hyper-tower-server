"""Algebraic terms for cyclic non-associative optics and string diagrams."""

from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
from typing import Dict, Tuple, Union


class Channel(str, Enum):
    PUB = "Pub"
    SEC = "Sec"


BOT_SYMBOL = "_BOT_"


@dataclass(frozen=True)
class ResAtom:
    name: str


@dataclass(frozen=True)
class ResSeq:
    left: "ResTerm"
    right: "ResTerm"


@dataclass(frozen=True)
class ResLoop:
    step_index: int
    body: "ResTerm"


ResTerm = Union[ResAtom, ResSeq, ResLoop]


@dataclass(frozen=True)
class CyclicOptic:
    cell_id: str
    residual: ResTerm
    channel: Channel = Channel.PUB
    sanitized: bool = False
    weight: int = 1


@dataclass(frozen=True)
class StringDiagram:
    nodes: Tuple[CyclicOptic, ...]
    edges: Tuple[Tuple[str, str], ...]
    sinks: Tuple[str, ...]


DEFAULT_MAGMA_TABLE: Dict[Tuple[str, str], str] = {
    ("e", "e"): "e",
    ("e", "a"): "a",
    ("e", "b"): "b",
    ("e", BOT_SYMBOL): BOT_SYMBOL,
    ("a", "e"): "a",
    ("a", "a"): "b",
    ("a", "b"): "a",
    ("a", BOT_SYMBOL): BOT_SYMBOL,
    ("b", "e"): "b",
    ("b", "a"): "a",
    ("b", "b"): BOT_SYMBOL,
    ("b", BOT_SYMBOL): BOT_SYMBOL,
    (BOT_SYMBOL, "e"): BOT_SYMBOL,
    (BOT_SYMBOL, "a"): BOT_SYMBOL,
    (BOT_SYMBOL, "b"): BOT_SYMBOL,
    (BOT_SYMBOL, BOT_SYMBOL): BOT_SYMBOL,
}
