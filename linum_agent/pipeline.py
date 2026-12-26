"""Task pipeline: DISCOVERING -> PLANNING -> ADMISSION -> (IMPLEMENTING -> SNAPSHOT_VERIFICATION
-> BUILDING -> TESTING -> REVIEWING -> ASSESSING)* -> AWAITING_OPERATOR_APPROVAL, with bounded
repair rounds. Every transition carries a reason; every stop is a named failure state."""

from __future__ import annotations

import uuid
from typing import Any, Dict, List, Optional

from . import candidate, gates, prompts, tribunal
from .agents import AgentError, parse_json_object
from .flow import Repair, Stop
from .fsm import ALLOWED_TRANSITIONS, transition_task
from .models import ALL_AGENTS, AgentId, TaskState
from .tools import ToolDispatcher, ToolResult
from .txn import digest_map, git_head, sha256_file

S = TaskState


class Pipeline:
    def __init__(self, engine: Any, task: Any) -> None:
        self.e, self.t = engine, task
        st = engine.settings
        task.branch_id = task.branch_id or task.task_id.replace("_", "-")
        self.txn = engine._txn(task)
        cmds = {"build": st.build_cmd, "test": st.test_cmd, "bench": st.bench_cmd}
        self.tools = ToolDispatcher(self.txn, task.branch_id, cmds, st.exec_timeout_s, self._approval_note)
        self.evidence: Dict[str, str] = {}
        self.plan = ""

    def _approval_note(self, summary: str) -> str:
        return (f"approval required: linum-agent approve {self.t.task_id} --candidate {self.t.candidate_hash}"
                f" ({summary[:200]})")

    def go(self, state: TaskState, reason: str, check_cancel: bool = True) -> None:
        if check_cancel and self.e.cancel_event.is_set():
            raise Stop(S.INTERRUPTED, "cancelled by operator")
        transition_task(self.e.store, self.t, state, reason)
        self.e.ledger.append("transition", {"task_id": self.t.task_id, "to": state.value, "reason": reason})
        self.e.record_event("transition", task=self.t.task_id, to=state.value, reason=reason)

    def tool(self, name: str, **args: Any) -> ToolResult:
        res = self.tools.dispatch(name, args)
        shown = {k: (v if k != "content" else f"<{len(v)} chars>") for k, v in args.items()}
        self.e.ledger.append("tool_execution", {"task_id": self.t.task_id, "tool": name, "args": shown,
                                                "ok": res.ok, "exit_code": res.exit_code, "digest": res.digest,
                                                "blocked_reason": res.blocked_reason,
                                                "stdout_tail": res.stdout[-1500:], "stderr_tail": res.stderr[-1500:]})
        self.e.record_event("tool", task=self.t.task_id, tool=name, ok=res.ok, exit_code=res.exit_code,
                            reason=res.blocked_reason, output=(res.stdout + res.stderr)[-3000:])
        return res

    def ask(self, agent: AgentId, prompt: str, max_tokens: Optional[int] = None) -> Dict[str, Any]:
        cap = (self.t.intent or {}).get("max_tokens_per_call")
        if cap:
            max_tokens = min(max_tokens or cap, cap)
        try:
            res = self.e.agents[agent].ask(prompt, max_tokens)
        except AgentError as exc:
            state = {"ADMISSION_DENIED": S.DENIED, "CANCELLED": S.INTERRUPTED}.get(exc.code, S.BLOCKED)
            raise Stop(state, f"{agent.value} inference failed: {exc}") from exc
        obj = parse_json_object(res.content)
        return obj if obj is not None else {"_malformed": res.content[:500]}

    # ---- stages -------------------------------------------------------------------
    def run(self) -> None:
        try:
            if self.t.state == S.RECEIVED:
                self.go(S.DISCOVERING, "task accepted")
            files = self.discover()
            self.go(S.PLANNING, f"baseline {self.t.baseline_hash[:12]} over {len(files)} scope files")
            self.plan_stage(files)
            self.go(S.ADMISSION, "plan accepted; re-checking live admission")
            self.admission_stage()
            self.go(S.IMPLEMENTING, "admission passed")
            self.rounds(files)
        except Stop as stop:
            self.finish(stop.state, stop.reason)

    def discover(self) -> Dict[str, Optional[str]]:
        if not self.t.target_paths:
            raise Stop(S.BLOCKED, "task declares no writable scope")
        for f in self.e.admit_models() or []:
            raise Stop(S.DENIED, f"admission denied: {f}")
        self.tools.baseline = self.txn.baseline(self.t.target_paths)
        self.t.baseline_files = dict(self.tools.baseline)
        self.t.baseline_hash = digest_map(self.t.baseline_files, git_head(self.e.settings.repo_root))
        self.t.transaction_id = self.t.transaction_id or f"txn_{uuid.uuid4().hex[:16]}"
        self.t.tool_permissions = list(gates.TOOL_PERMISSIONS)
        for a in ALL_AGENTS:
            self.e.agents[a].begin_task(self.t.task_id)
        files: Dict[str, Optional[str]] = {}
        for rel in self.t.target_paths:
            r = self.tool("read_file", path=rel)
            files[rel] = r.stdout if r.ok else None
        self.evidence["listing"] = self.tool("list_files", path=".").stdout
        return files

    def plan_stage(self, files: Dict[str, Optional[str]]) -> None:
        obj = self.ask(AgentId.ARCHITECT, prompts.plan_prompt(self.t.title, prompts.requirement(self.t), self.t.target_paths,
                                                              self.evidence["listing"], files))
        if not isinstance(obj.get("plan"), str) or not obj["plan"].strip():
            raise Stop(S.BLOCKED, "A01_ARCHITECT returned no usable plan (malformed response)")
        self.plan = obj["plan"] + "\nSTEPS: " + "; ".join(map(str, obj.get("steps", []) or []))
        self.t.artifacts["plan"] = self.plan

    def admission_stage(self) -> None:
        self.e.admissions.clear()
        for f in self.e.admit_models():
            raise Stop(S.DENIED, f"admission denied at ADMISSION: {f}")

    def rounds(self, files: Dict[str, Optional[str]]) -> None:
        objections: List[str] = []
        while True:
            try:
                self.one_round(files, objections)
                return
            except Repair as rep:
                if self.t.repair_round >= self.t.max_repair_rounds:
                    raise Stop(S.FAILED, f"repair budget exhausted: {'; '.join(rep.objections)[:400]}") from rep
                self.t.repair_round += 1
                objections = rep.objections
                self.go(S.IMPLEMENTING, f"repair round {self.t.repair_round}: {'; '.join(objections)[:300]}")

    def one_round(self, files: Dict[str, Optional[str]], objections: List[str]) -> None:
        candidate.propose(self, files, objections)
        self.go(S.SNAPSHOT_VERIFICATION, f"candidate {self.t.candidate_hash[:12]} staged; gates clean")
        snap = self.tool("verify_snapshot")
        self.t.snapshot_receipt, self.t.snapshot_verified = snap.stdout, snap.ok
        if not snap.ok:
            raise Stop(S.BLOCKED, f"snapshot verification failed: {snap.stderr}")
        self.t.snapshot_hash = sha256_file(self.e.settings.snapshots_dir / f"{self.t.task_id}.ll") or ""
        self.go(S.BUILDING, "snapshot verified")
        self.exec_stage("compile", "build")
        self.go(S.TESTING, "build passed in sandbox")
        self.exec_stage("run_tests", "test")
        self.go(S.REVIEWING, "tests passed in sandbox")
        try:
            tribunal.review(self)
            self.go(S.ASSESSING, "deterministic gates, five non-author PASS votes and execution checks passed")
            tribunal.assess(self)
        except tribunal.TribunalRejected as rej:
            raise Repair(rej.objections) from rej
        problems = gates.manifest_problems(self.t)
        if problems:
            raise Stop(S.BLOCKED, f"candidate manifest incomplete: {'; '.join(problems)}")
        self.t.candidate_manifest_hash = gates.manifest_hash(self.t)
        self.e.ledger.append("candidate_manifest", {**gates.manifest(self.t),
                                                    "manifest_hash": self.t.candidate_manifest_hash})
        note = self.tool("request_operator_approval", summary=self.t.title).stderr
        self.go(S.AWAITING_OPERATOR_APPROVAL, f"{note} manifest={self.t.candidate_manifest_hash}")

    def exec_stage(self, tool: str, label: str) -> None:
        res = self.tool(tool)
        self.evidence[f"{label}_exit_{res.exit_code}"] = res.stdout + res.stderr
        ev = gates.evidence_digest(label, res.exit_code, res.stdout + res.stderr)
        setattr(self.t, f"{label}_evidence", {**ev, "candidate_hash": self.t.candidate_hash,
                                              "command": getattr(self.e.settings, f"{label}_cmd")})
        if res.blocked_reason in ("sandbox_unavailable", "command_not_configured") or res.exit_code == 124:
            raise Stop(S.BLOCKED, f"{label} blocked: {res.blocked_reason or 'timeout'}")
        if not res.ok:
            raise Repair([f"{label} failed (exit {res.exit_code}): {prompts.tail(res.stderr or res.stdout, 800)}"])

    def finish(self, state: TaskState, reason: str) -> None:
        self.t.blocked_reason = reason
        if self.t.candidate_files:
            res, verified, detail = self.txn.rollback(self.t.branch_id, self.t.baseline_files)
            self.t.rollback_verified = verified
            self.e.ledger.append("rollback", {"task_id": self.t.task_id, "verified": verified, "detail": detail})
            reason = f"{reason} | rollback: {detail}"
        if state not in ALLOWED_TRANSITIONS.get(self.t.state, []):
            reason = f"{state.value} not reachable from {self.t.state.value}: {reason}"
            state = S.BLOCKED
        self.go(state, reason, check_cancel=False)
