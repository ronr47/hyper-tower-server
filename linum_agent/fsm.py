"""Persistent task FSM: atomic state files, reasoned transitions, interruption recovery."""

from __future__ import annotations

import dataclasses
import fcntl
import json
import os
from datetime import datetime, timezone
from pathlib import Path
from typing import Dict, List

from .models import (
    NON_RESUMABLE_PARKED,
    TERMINAL_STATES,
    AgentId,
    ReviewRecord,
    TaskRecord,
    TaskState,
    TransitionRecord,
    Verdict,
)

S = TaskState
_STOP = [S.BLOCKED, S.FAILED, S.INTERRUPTED]
ALLOWED_TRANSITIONS: Dict[TaskState, List[TaskState]] = {
    S.RECEIVED: [S.DISCOVERING, S.DENIED, S.INTERRUPTED],
    S.DISCOVERING: [S.PLANNING, S.DENIED, *_STOP],
    S.PLANNING: [S.ADMISSION, S.DENIED, *_STOP],
    S.ADMISSION: [S.IMPLEMENTING, S.DENIED, *_STOP],
    S.IMPLEMENTING: [S.SNAPSHOT_VERIFICATION, S.IMPLEMENTING, *_STOP],  # self-loop = repair after rejected patch
    S.SNAPSHOT_VERIFICATION: [S.BUILDING, *_STOP],
    S.BUILDING: [S.TESTING, S.IMPLEMENTING, *_STOP],
    S.TESTING: [S.REVIEWING, S.IMPLEMENTING, *_STOP],
    S.REVIEWING: [S.ASSESSING, S.IMPLEMENTING, *_STOP],
    S.ASSESSING: [S.AWAITING_OPERATOR_APPROVAL, S.IMPLEMENTING, *_STOP],
    S.AWAITING_OPERATOR_APPROVAL: [S.COMMITTED, S.ROLLED_BACK, S.FAILED, S.BLOCKED],
    S.COMMITTED: [],
    S.DENIED: [],
    S.BLOCKED: [S.DISCOVERING, S.ROLLED_BACK],
    S.FAILED: [S.ROLLED_BACK, S.IMPLEMENTING],
    S.ROLLED_BACK: [],
    S.INTERRUPTED: [S.DISCOVERING, S.ROLLED_BACK],
}


class IllegalTransition(RuntimeError):
    pass


def _now() -> str:
    return datetime.now(timezone.utc).isoformat()


class StateStore:
    def __init__(self, state_dir: Path) -> None:
        self.state_dir = state_dir
        state_dir.mkdir(parents=True, exist_ok=True)
        os.chmod(state_dir, 0o700)
        self._locks: Dict[str, int] = {}

    def path_for(self, task_id: str) -> Path:
        if not task_id.replace("_", "").isalnum():
            raise ValueError(f"invalid task id: {task_id!r}")
        return self.state_dir / f"{task_id}.json"

    def save(self, task: TaskRecord) -> None:
        data = dataclasses.asdict(task)
        data["state"] = task.state.value
        for r in data["reviews"]:
            r["reviewer"] = AgentId(r["reviewer"]).value
            r["verdict"] = Verdict(r["verdict"]).value
        final = self.path_for(task.task_id)
        tmp = final.with_suffix(".json.tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_CLOEXEC, 0o600)
        try:
            os.write(fd, json.dumps(data, indent=2).encode("utf-8"))
            os.fsync(fd)
        finally:
            os.close(fd)
        os.replace(tmp, final)
        dfd = os.open(self.state_dir, os.O_RDONLY)
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)

    def load(self, task_id: str) -> TaskRecord:
        return self.from_dict(json.loads(self.path_for(task_id).read_text(encoding="utf-8")))

    @staticmethod
    def from_dict(raw: dict) -> TaskRecord:
        raw = dict(raw)
        raw["state"] = TaskState(raw["state"])
        raw["transitions"] = [TransitionRecord(**t) for t in raw.get("transitions", [])]
        raw["reviews"] = [ReviewRecord(**{**r, "reviewer": AgentId(r["reviewer"]), "verdict": Verdict(r["verdict"])})
                          for r in raw.get("reviews", [])]
        known = {f.name for f in dataclasses.fields(TaskRecord)}
        return TaskRecord(**{k: v for k, v in raw.items() if k in known})

    def list_ids(self) -> List[str]:
        return sorted(p.stem for p in self.state_dir.glob("task_*.json"))

    # Ownership: a running task holds an exclusive flock on <task>.lock.
    def claim(self, task_id: str) -> bool:
        fd = os.open(self.state_dir / f"{task_id}.lock", os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            os.close(fd)
            return False
        self._locks[task_id] = fd
        return True

    def release(self, task_id: str) -> None:
        fd = self._locks.pop(task_id, None)
        if fd is not None:
            fcntl.flock(fd, fcntl.LOCK_UN)
            os.close(fd)


def transition_task(store: StateStore, task: TaskRecord, next_state: TaskState, reason: str) -> None:
    if not reason or not reason.strip():
        raise ValueError("transition requires a non-empty reason")
    if next_state not in ALLOWED_TRANSITIONS.get(task.state, []):
        raise IllegalTransition(f"illegal transition {task.state.value} -> {next_state.value}")
    task.transitions.append(TransitionRecord(task.state.value, next_state.value, reason.strip(), _now()))
    task.state = next_state
    store.save(task)


def recover_interrupted(store: StateStore) -> List[str]:
    """Mark tasks left mid-flight by a dead process as INTERRUPTED; returns their ids."""
    recovered: List[str] = []
    for task_id in store.list_ids():
        task = store.load(task_id)
        # RECEIVED = queued, never started; AWAITING_OPERATOR_APPROVAL = parked on purpose.
        if task.state in TERMINAL_STATES or task.state in NON_RESUMABLE_PARKED or task.state == TaskState.RECEIVED:
            continue
        if not store.claim(task_id):
            continue  # a live process owns it
        try:
            transition_task(store, task, TaskState.INTERRUPTED,
                            f"owning process ended while in {task.state.value}; not completed")
            recovered.append(task_id)
        finally:
            store.release(task_id)
    return recovered
