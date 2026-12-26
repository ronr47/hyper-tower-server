"""Engine lifecycle: agents, admission probe, task submission, run/resume, cancel,
operator approval (promotion) and rejection (verified rollback)."""

from __future__ import annotations

import threading
import time
import uuid
from collections import deque
from pathlib import Path
from typing import Deque, Dict, Iterable, List, Optional

from . import promotion
from .admission import AdmissionDecision, ProviderSpec, live_admission
from .agents import Agent
from .config import Settings
from .fsm import StateStore, recover_interrupted, transition_task
from .intent import compile_intent
from .ledger import AuditLedger
from .models import ALL_AGENTS, AgentId, TaskRecord, TaskState
from .scheduler import InferenceGate
from .specsh import Specsh, discover_specsh
from .txn import Transaction

STREAM_TAIL = 4000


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
        self.streams: Dict[str, str] = {}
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
        shared = len({str(self.settings.model_for(a)) for a in ALL_AGENTS}) == 1
        if shared:
            m = self.settings.model_for(ALL_AGENTS[0])
            self.ledger.append("model_disclosure", {"note": "all six roles are separate inference passes on one "
                                                            "shared model", "model": m.model_id,
                                                    "endpoint": m.endpoint, "slots": min_slots})
        for agent in ALL_AGENTS:
            m = self.settings.model_for(agent)
            facts = self.admissions[f"{m.provider}|{m.endpoint}|{m.model_id}"].facts
            self.agents[agent] = Agent(agent, m, self.settings.budget_for(agent), self.gate, self.ledger, 8192,
                                       self.settings.request_timeout_s, facts.context_capacity if facts else None,
                                       self.cancel_event, self.record_event, shared)
        return []

    # ---- tasks --------------------------------------------------------------------
    def create_task(self, title: str, prompt: str, scope: Iterable[str] = (), criteria: Iterable[str] = (),
                    max_repairs: Optional[int] = None, max_tokens_per_call: Optional[int] = None) -> TaskRecord:
        """L01: compile the operator request into a hashed IntentContract, then persist the task.
        Raises IntentValidationError (nothing persisted) when the request cannot compile safely."""
        contract = compile_intent(title, prompt, explicit_scope=scope, acceptance_criteria=criteria,
                                  max_repairs=self.settings.max_repair_rounds if max_repairs is None else max_repairs,
                                  max_tokens_per_call=max_tokens_per_call, repo_root=self.settings.repo_root)
        task = TaskRecord(task_id=f"task_{uuid.uuid4().hex[:12]}", run_id=f"run_{uuid.uuid4().hex[:12]}",
                          title=contract.task_title, prompt=contract.goal, target_paths=list(contract.scope_paths),
                          max_repair_rounds=contract.max_repairs, intent=contract.to_dict(),
                          contract_hash=contract.contract_hash)
        self.store.save(task)
        self.ledger.append("task_created", {"run_id": task.run_id, "task_id": task.task_id, "title": task.title,
                                            "scope": task.target_paths, "contract": contract.to_dict()})
        return task

    def recover(self) -> List[str]:
        ids = recover_interrupted(self.store)
        for tid in ids:
            self.ledger.append("task_interrupted_recovered", {"task_id": tid})
        return ids

    def record_event(self, kind: str, **data: object) -> None:
        if kind == "agent_delta":  # live token stream: bounded per-agent buffer, not the event log
            agent = str(data.get("agent"))
            self.streams[agent] = (self.streams.get(agent, "") + str(data.get("text", "")))[-STREAM_TAIL:]
            return
        if kind == "agent_start":
            self.streams[str(data.get("agent"))] = ""
        self.events.append({"kind": kind, "t": round(time.time(), 3), **data})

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

    def _refuse(self, task: TaskRecord, state: TaskState, reason: str) -> TaskRecord:
        transition_task(self.store, task, state, reason)
        self.ledger.append("transition", {"task_id": task.task_id, "to": state.value, "reason": reason})
        return task

    def approve(self, task_id: str, operator: str, candidate_hash: str) -> TaskRecord:
        return promotion.approve(self, task_id, operator, candidate_hash)

    def reject(self, task_id: str, operator: str) -> TaskRecord:
        return promotion.reject(self, task_id, operator)

    def state_path(self) -> Path:
        return self.settings.state_dir
