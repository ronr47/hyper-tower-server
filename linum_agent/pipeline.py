"""Task pipeline: DISCOVERING -> PLANNING -> ADMISSION -> (IMPLEMENTING -> SNAPSHOT_VERIFICATION
-> BUILDING -> TESTING -> REVIEWING -> ASSESSING)* -> AWAITING_OPERATOR_APPROVAL, with bounded
repair rounds. Every transition carries a reason; every stop is a named failure state."""

from __future__ import annotations

from typing import Any, Dict, List, Optional

from . import prompts
from .agents import AgentError, parse_json_object
from .fsm import ALLOWED_TRANSITIONS, transition_task
from .models import ALL_AGENTS, AgentId, ReviewRecord, TaskState, Verdict
from .review import evaluate_reviews, parse_review, stale_reviews
from .tools import ToolDispatcher, ToolResult
from .txn import digest_map, git_head

S = TaskState


class Stop(Exception):
    def __init__(self, state: TaskState, reason: str) -> None:
        super().__init__(reason)
        self.state, self.reason = state, reason


class Repair(Exception):
    def __init__(self, objections: List[str]) -> None:
        super().__init__("; ".join(objections))
        self.objections = objections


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
        try:
            res = self.e.agents[agent].ask(prompt, max_tokens)
        except AgentError as exc:
            state = S.DENIED if exc.code == "ADMISSION_DENIED" else S.BLOCKED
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
        for a in ALL_AGENTS:
            self.e.agents[a].begin_task(self.t.task_id)
        files: Dict[str, Optional[str]] = {}
        for rel in self.t.target_paths:
            r = self.tool("read_file", path=rel)
            files[rel] = r.stdout if r.ok else None
        self.evidence["listing"] = self.tool("list_files", path=".").stdout
        return files

    def plan_stage(self, files: Dict[str, Optional[str]]) -> None:
        obj = self.ask(AgentId.ARCHITECT, prompts.plan_prompt(self.t.title, self.t.prompt, self.t.target_paths,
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
        obj = self.ask(AgentId.ENGINEER, prompts.implement_prompt(self.t.title, self.t.prompt, self.plan, files,
                                                                  objections), max_tokens=3000)
        proposed = obj.get("files")
        if not isinstance(proposed, list) or not proposed:
            raise Repair(["A02_ENGINEER response malformed: no files[] array"])
        self.tools.candidate = {}
        for item in proposed:
            if not isinstance(item, dict):
                raise Repair(["files[] entry is not an object"])
            extra = {}
            if self.t.baseline_files.get(str(item.get("path"))):
                extra["expected_sha256"] = self.t.baseline_files[str(item.get("path"))]
            r = self.tool("propose_patch", path=item.get("path"), content=item.get("content"), **extra)
            if not r.ok:
                if r.blocked_reason == "source_hash_mismatch":
                    raise Stop(S.BLOCKED, r.stderr)
                raise Repair([f"patch rejected: {r.stderr}"])
        self.set_candidate()
        self.go(S.SNAPSHOT_VERIFICATION, f"candidate {self.t.candidate_hash[:12]} staged")
        snap = self.tool("verify_snapshot")
        self.t.snapshot_receipt, self.t.snapshot_verified = snap.stdout, snap.ok
        if not snap.ok:
            raise Stop(S.BLOCKED, f"snapshot verification failed: {snap.stderr}")
        self.go(S.BUILDING, "snapshot verified")
        self.exec_stage("compile", "build")
        self.go(S.TESTING, "build passed in sandbox")
        self.exec_stage("run_tests", "test")
        self.go(S.REVIEWING, "tests passed in sandbox")
        self.review_stage()
        self.go(S.ASSESSING, "five non-author PASS votes and execution checks passed")
        self.assess_stage()
        note = self.tool("request_operator_approval", summary=self.t.title).stderr
        self.go(S.AWAITING_OPERATOR_APPROVAL, note)

    def set_candidate(self) -> None:
        staged = self.txn.stage(self.tools.candidate)
        new_hash = digest_map(dict(staged), self.t.baseline_hash)
        if new_hash != self.t.candidate_hash and self.t.reviews:
            stale = stale_reviews(self.t.reviews, self.t.baseline_hash, new_hash)
            self.e.ledger.append("reviews_invalidated", {"task_id": self.t.task_id, "count": len(stale),
                                                         "old_candidate": self.t.candidate_hash,
                                                         "new_candidate": new_hash})
            self.t.reviews = []
        self.t.candidate_files, self.t.candidate_hash = dict(staged), new_hash

    def exec_stage(self, tool: str, label: str) -> None:
        res = self.tool(tool)
        self.evidence[f"{label}_exit_{res.exit_code}"] = res.stdout + res.stderr
        if res.blocked_reason in ("sandbox_unavailable", "command_not_configured") or res.exit_code == 124:
            raise Stop(S.BLOCKED, f"{label} blocked: {res.blocked_reason or 'timeout'}")
        if not res.ok:
            raise Repair([f"{label} failed (exit {res.exit_code}): {prompts.tail(res.stderr or res.stdout, 800)}"])

    def review_stage(self) -> None:
        diff = self.tool("inspect_diff").stdout
        self.evidence["diff"] = diff
        for reviewer in ALL_AGENTS:
            if reviewer == AgentId(self.t.author):
                continue
            obj = self.ask(reviewer, prompts.review_prompt(prompts.ROLE_FOCUS[reviewer.value], self.t.title,
                                                           self.t.prompt, diff, self.exec_evidence()))
            verdict, objections, ev = parse_review(None if "_malformed" in obj else obj)
            rec = ReviewRecord(self.t.task_id, self.t.baseline_hash, self.t.candidate_hash, reviewer, verdict,
                               ev, objections)
            self.t.reviews.append(rec)
            self.e.ledger.append("review_vote", {**rec.__dict__, "reviewer": reviewer.value, "verdict": verdict.value})
        ok, why, active = evaluate_reviews(self.t.reviews, AgentId(self.t.author), self.t.baseline_hash,
                                           self.t.candidate_hash, execution_checks_passed=True)
        self.e.store.save(self.t)
        if not ok:
            raise Repair([f"{why}"] + [f"{r.reviewer.value}: {o}" for r in active if r.verdict != Verdict.PASS
                                       for o in r.material_objections])

    def exec_evidence(self) -> Dict[str, str]:
        return {k: v for k, v in self.evidence.items() if k.startswith(("build_", "test_"))}

    def assess_stage(self) -> None:
        verdicts = [f"{r.reviewer.value}={r.verdict.value}" for r in self.t.reviews]
        obj = self.ask(AgentId.ASSESSOR, prompts.assess_prompt(self.t.title, self.t.prompt, self.plan,
                                                               self.evidence.get("diff", ""), verdicts,
                                                               self.exec_evidence()))
        verdict, objections, _ = parse_review(None if "_malformed" in obj else obj)
        self.t.artifacts["assessment"] = {"verdict": verdict.value, "objections": objections}
        if verdict != Verdict.PASS:
            raise Repair([f"A06_ASSESSOR {verdict.value}: {'; '.join(objections)}"])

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
