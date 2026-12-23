"""Bounded FIFO gate in front of the inference server's slots.

With one llama-server slot every model request is serialized; callers beyond `max_queue`
are rejected immediately and waiters give up after `wait_s` (both are explicit errors).
"""

from __future__ import annotations

import threading
import time
from collections import deque
from contextlib import contextmanager
from typing import Deque, Dict, Iterator, List, Optional


class QueueRejected(RuntimeError):
    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code


class InferenceGate:
    def __init__(self, slots: int, max_queue: int, wait_s: float) -> None:
        if slots < 1 or max_queue < 1 or wait_s <= 0:
            raise ValueError("slots, max_queue and wait_s must be positive")
        self.slots = slots
        self.max_queue = max_queue
        self.wait_s = wait_s
        self._cv = threading.Condition()
        self._waiting: Deque[str] = deque()
        self._running: Dict[str, float] = {}
        self.max_observed_running = 0
        self.completed = 0

    def snapshot(self) -> Dict[str, object]:
        with self._cv:
            return {"slots": self.slots, "running": sorted(self._running), "waiting": list(self._waiting),
                    "completed": self.completed, "max_observed_running": self.max_observed_running}

    @contextmanager
    def acquire(self, ticket: str) -> Iterator[None]:
        with self._cv:
            if len(self._waiting) >= self.max_queue:
                raise QueueRejected("QUEUE_FULL", f"{len(self._waiting)} waiting >= max_queue={self.max_queue}")
            self._waiting.append(ticket)
            deadline = time.monotonic() + self.wait_s
            try:
                while not (self._waiting[0] == ticket and len(self._running) < self.slots):
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise QueueRejected("QUEUE_TIMEOUT", f"{ticket} waited > {self.wait_s}s")
                    self._cv.wait(remaining)
            except BaseException:
                self._waiting.remove(ticket)
                self._cv.notify_all()
                raise
            self._waiting.popleft()
            self._running[ticket] = time.monotonic()
            self.max_observed_running = max(self.max_observed_running, len(self._running))
            self._cv.notify_all()
        try:
            yield
        finally:
            with self._cv:
                self._running.pop(ticket, None)
                self.completed += 1
                self._cv.notify_all()

    def running(self) -> List[str]:
        with self._cv:
            return sorted(self._running)

    def depth(self) -> Optional[int]:
        with self._cv:
            return len(self._waiting)
