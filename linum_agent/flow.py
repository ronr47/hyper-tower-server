"""Pipeline control-flow signals: Stop ends the task in a named state; Repair asks for another
bounded implementation round with the given objections."""

from __future__ import annotations

from typing import List

from .models import TaskState


class Stop(Exception):
    def __init__(self, state: TaskState, reason: str) -> None:
        super().__init__(reason)
        self.state, self.reason = state, reason


class Repair(Exception):
    def __init__(self, objections: List[str]) -> None:
        super().__init__("; ".join(objections))
        self.objections = objections
