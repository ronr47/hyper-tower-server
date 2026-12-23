"""Engine lifecycle: agents, admission probe, task submission, run/resume, cancel,
operator approval (promotion) and rejection (verified rollback)."""

from __future__ import annotations

import json
import threading
import uuid
from collections import deque
from pathlib import Path
from typing import Deque, Dict, List, Optional

from .admission import AdmissionDecision, ProviderSpec, live_admission
from .agents import Agent
from .config import Settings
from .fsm import StateStore, recover_interrupted, transition_task
from .ledger import AuditLedger
from .models import ALL_AGENTS, AgentId, TaskRecord, TaskState
from .scheduler import InferenceGate
from .specsh import Specsh, discover_specsh
from .txn import Transaction, sha256_file


class SovereignEngine:
    def __init__(self, settings: Settings) -> None:
        self.settings = settings.prepare()
        self.ledger = AuditLedger(settings.ledger_path)
        self.store = StateStore(settings.tasks_dir)
        self.specsh = Specsh(discover_specsh(settings.specsh_bin), settings.staging_dir)
        self.gate: Optional[InferenceGate] = None
        self.agents: Dict[AgentId, Agent] = {}
        self.admissions: Dict[str, AdmissionDecision] = {}
        self.events: Deque[Dict[str, object]] = deque(maxlen=200)
        self.cancel_event = threading.Event()
        self.current_task: Optional[str] = None

    # ---- admission and agents -------------------------------------------------
    def admit_models(self) -> List[str]:
        """Live-admit every distinct role model; build the gate and agents on success."""
        failures: List[str] = []
        min_slots: Optional[int] = None
        for agent in ALL_AGENTS:
            m = self.settings.model_for(agent)
            key = f"{m.provider}|{m.endpoint}|{m.model_id}"
            if key not in self.admissions:
                spec = ProviderSpec(m.provider, m.endpoint, m.model_id, min_ctx=8192)
                dec = live_admission(spec, self.settings.vxnqr_path, self.settings.state_dir)
                self.admissions[key] = dec
                self.ledger.append("admission_decision", {"model": key, "passed": dec.passed, "reasons": dec.reasons,
                                                          "vxnqr_receipt": dec.vxnqr_receipt,
                                                          "receipt_kind": dec.receipt_kind,
                                                          "vxnqr_checks": dec.vxnqr_checks})
            dec = self.admissions[key]
            if not dec.passed:
                failures.append(f"{agent.value}:{';'.join(dec.reasons)}")
            elif dec.facts and dec.facts.total_slots:
                min_slots = dec.facts.total_slots if min_slots is None else min(min_slots, dec.facts.total_slots)
        if failures:
            return failures
        self.gate = InferenceGate(min_slots or 1, self.settings.max_queue, self.settings.queue_wait_s)
        for agent in ALL_AGENTS:
            m = self.settings.model_for(agent)
            facts = self.admissions[f"{m.provider}|{m.endpoint}|{m.model_id}"].facts
            self.agents[agent] = Agent(agent, m, self.settings.budget_for(agent), self.gate, self.ledger, 8192,
                                       self.settings.request_timeout_s, facts.context_capacity if facts else None)
        return []

    # ---- tasks --------------------------------------------------------------------
    def create_task(self, title: str, prompt: str, scope: List[str]) -> TaskRecord:
        task = TaskRecord(task_id=f"task_{uuid.uuid4().hex[:12]}", run_id=f"run_{uuid.uuid4().hex[:12]}",
                          title=title.strip()[:200], prompt=prompt.strip()[:8000], target_paths=list(scope),
                          max_repair_rounds=self.settings.max_repair_rounds)
        self.store.save(task)
        self.ledger.append("task_created", {"run_id": task.run_id, "task_id": task.task_id, "title": task.title,
                                            "scope": task.target_paths})
        return task

    def recover(self) -> List[str]:
        ids = recover_interrupted(self.store)
        for tid in ids:
            self.ledger.append("task_interrupted_recovered", {"task_id": tid})
        return ids

    def record_event(self, kind: str, **data: object) -> None:
        self.events.append({"kind": kind, **data})

    def run(self, task_id: str) -> TaskRecord:
        from .pipeline import Pipeline
        if not self.store.claim(task_id):
            raise RuntimeError(f"{task_id} is already owned by a running process")
        self.current_task = task_id
        task = self.store.load(task_id)
        try:
            if task.state == TaskState.INTERRUPTED:
                transition_task(self.store, task, TaskState.DISCOVERING, "operator resumed interrupted task")
            Pipeline(self, task).run()
        except KeyboardInterrupt:
            transition_task(self.store, task, TaskState.INTERRUPTED, "operator interrupt (SIGINT)")
            self.ledger.append("transition", {"task_id": task_id, "to": "INTERRUPTED", "reason": "SIGINT"})
        finally:
            self.store.release(task_id)
            self.current_task = None
        return task

    # ---- operator decisions -------------------------------------------------------
    def _txn(self, task: TaskRecord) -> Transaction:
        return Transaction(self.settings.repo_root, self.specsh, self.settings.staging_dir, task.task_id,
                           task.target_paths)

    def _staged_candidate(self, task: TaskRecord) -> Optional[Dict[str, str]]:
        staged = self.settings.staging_dir / task.task_id / "candidate"
        files: Dict[str, str] = {}
        for rel, digest in task.candidate_files.items():
            p = staged / rel
            if sha256_file(p) != digest:
                return None
            files[rel] = p.read_text(encoding="utf-8")
        return files

    def approve(self, task_id: str, operator: str, candidate_hash: str) -> TaskRecord:
        task = self.store.load(task_id)
        if task.state != TaskState.AWAITING_OPERATOR_APPROVAL:
            raise RuntimeError(f"{task_id} is {task.state.value}, not awaiting approval")
        if candidate_hash != task.candidate_hash:
            raise RuntimeError("approval names a different candidate hash; refusing")
        rec = {"task_id": task_id, "operator": operator, "candidate_hash": candidate_hash}
        (self.settings.approvals_dir / f"{task_id}.json").write_text(json.dumps(rec), encoding="utf-8")
        self.ledger.append("operator_approval", rec)
        txn = self._txn(task)
        if txn.baseline(task.baseline_files) != task.baseline_files:
            transition_task(self.store, task, TaskState.BLOCKED, "repository scope changed since baseline")
            return task
        files = self._staged_candidate(task)
        if files is None:
            transition_task(self.store, task, TaskState.FAILED, "staged candidate does not match recorded hashes")
            return task
        res = txn.promote(task.branch_id + "-promote", files, task.candidate_files)
        self.ledger.append("promotion", {"task_id": task_id, "exit_code": res.exit_code, "report": res.report,
                                         "stderr_tail": res.stderr[-2000:]})
        if res.ok:
            task.operator_approved = True
            transition_task(self.store, task, TaskState.COMMITTED, "operator approved; specsh --commit verified")
        else:
            reason = "sandbox unavailable" if not res.sandbox_ok else f"promotion failed exit={res.exit_code}"
            transition_task(self.store, task, TaskState.BLOCKED if not res.sandbox_ok else TaskState.FAILED, reason)
        return task

    def reject(self, task_id: str, operator: str) -> TaskRecord:
        task = self.store.load(task_id)
        res, verified, detail = self._txn(task).rollback(task.branch_id, task.baseline_files)
        task.rollback_verified = verified
        self.ledger.append("rollback", {"task_id": task_id, "operator": operator, "verified": verified,
                                        "detail": detail, "exit_code": res.exit_code})
        if verified:
            transition_task(self.store, task, TaskState.ROLLED_BACK, f"operator {operator} rejected; {detail}")
        else:
            self.store.save(task)
        return task

    def state_path(self) -> Path:
        return self.settings.state_dir
