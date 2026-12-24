"""L14 integration: build a portable SessionBundle from real engine state, and restore one.

What travels: task records (contract, scope, baseline/candidate hashes, transitions, reviews, evidence
digests), the ledger verification result, operator settings without secrets, and the security
boundaries. What never travels: agent system prompts and conversation history, credentials, staged
candidate bytes and snapshot images (only their hashes). Imported in-flight tasks therefore resume
from DISCOVERING with a fresh baseline and transaction; nothing imported can be promoted directly.
"""

from __future__ import annotations

import json
import time
from typing import Any, Dict, List, Optional, Tuple

from .fsm import StateStore
from .ledger import AuditLedger
from .models import TaskState, TransitionRecord
from .policy import PROTECTED_NAMES, PROTECTED_PARTS
from .session import SessionBundle, SessionError, create_session_bundle

TERMINAL = {TaskState.COMMITTED, TaskState.ROLLED_BACK, TaskState.DENIED, TaskState.FAILED}
ARCHITECTURE = ("Linum Sovereign Code runtime: L01 intent contract -> L02 persistent FSM -> six role agents "
                "(separate inference passes) -> typed tools -> specsh speculative execution -> HTLFS snapshot "
                "-> sandboxed build/test -> deterministic gates + five non-author reviews -> operator approval "
                "-> specsh --commit with post-promotion hash check; append-only hash-chained ledger.")
_RESET_ON_RESUME = ("transaction_id", "candidate_hash", "snapshot_receipt", "snapshot_hash", "branch_id",
                    "candidate_manifest_hash", "blocked_reason")


def _task_dicts(engine: Any, task_ids: Optional[List[str]]) -> List[Dict[str, Any]]:
    ids = task_ids or engine.store.list_ids()
    return [json.loads(engine.store.path_for(t).read_text(encoding="utf-8")) for t in ids]


def build_bundle(engine: Any, task_ids: Optional[List[str]] = None) -> SessionBundle:
    tasks = _task_dicts(engine, task_ids)
    st = engine.settings
    ok, n, err = AuditLedger.verify(st.ledger_path)
    verified, defects, pending, rejected = [f"ledger chain ok={ok} entries={n} err={err}"], [], [], []
    hashes: Dict[str, str] = {}
    paths: List[str] = []
    for t in tasks:
        tid, state = t["task_id"], t["state"]
        paths += t.get("target_paths", [])
        verified.append(f"{tid}: {state} snapshot_verified={t.get('snapshot_verified')} "
                        f"rollback_verified={t.get('rollback_verified')} approved={t.get('operator_approved')}")
        if state not in {s.value for s in TERMINAL} or state == "FAILED":
            defects.append(f"{tid}: {state}: {t.get('blocked_reason', '')}"[:500])
        defects += [f"{tid}: security: {f}" for f in t.get("security_findings", [])]
        if state == TaskState.AWAITING_OPERATOR_APPROVAL.value:
            pending.append(f"{tid}: awaiting approval of candidate {t.get('candidate_hash')} (not portable: "
                           "staged bytes stay on the origin host)")
        elif state in (TaskState.INTERRUPTED.value, TaskState.BLOCKED.value):
            pending.append(f"{tid}: resume with `linum-agent run {tid}`")
        rejected += [f"{tid}: {r['reviewer']} {r['verdict']}: {o}"[:300] for r in t.get("reviews", [])
                     if r.get("verdict") != "PASS" for o in r.get("material_objections", [])]
        rejected += [f"{tid}: {x['reason']}"[:300] for x in t.get("transitions", []) if "repair round" in x.get("reason", "")]
        for k in ("contract_hash", "baseline_hash", "candidate_hash", "snapshot_hash", "candidate_manifest_hash"):
            if t.get(k):
                hashes[f"{tid}:{k}"] = t[k]
        hashes.update({f"{tid}:baseline:{p}": h for p, h in (t.get("baseline_files") or {}).items() if h})
        hashes.update({f"{tid}:candidate:{p}": h for p, h in (t.get("candidate_files") or {}).items()})
    m = st.default_model
    prefs = {"provider": m.provider, "endpoint": m.endpoint, "model": m.model_id,
             "role_models": {k.value: v.model_id for k, v in st.role_models.items()},
             "max_repair_rounds": st.max_repair_rounds, "build_cmd": st.build_cmd, "test_cmd": st.test_cmd,
             "request_timeout_s": st.request_timeout_s}
    boundaries = ["loopback-only inference; proxies and redirects refused", "execution only via specsh --exec; "
                  "no host fallback", f"never writable: {sorted(PROTECTED_PARTS | PROTECTED_NAMES)}",
                  "promotion only with operator approval bound to candidate and manifest hashes"]
    return create_session_bundle(project_root_label=st.repo_root.name, architecture_summary=ARCHITECTURE,
                                 file_paths=sorted(set(paths)), verified_results=verified,
                                 unresolved_defects=defects, artifact_hashes=hashes,
                                 task_state={"tasks": tasks}, pending_operations=pending,
                                 rejected_approaches=rejected, operator_preferences=prefs,
                                 security_boundaries=boundaries,
                                 provider_hint=f"{m.provider}:{m.model_id}@{m.endpoint}")


def restore_bundle(engine: Any, bundle: SessionBundle) -> Tuple[List[str], List[str]]:
    """Import task records. Returns (imported, skipped). Existing local tasks are never overwritten."""
    raw_tasks = (bundle.task_state or {}).get("tasks")
    if not isinstance(raw_tasks, list):
        raise SessionError("task_state.tasks must be a list")
    imported, skipped = [], []
    for raw in raw_tasks:
        if not isinstance(raw, dict) or not isinstance(raw.get("task_id"), str):
            raise SessionError("malformed task record in bundle")
        tid = raw["task_id"]
        try:
            local = engine.store.path_for(tid)  # validates the id format
        except ValueError as exc:
            raise SessionError(str(exc)) from exc
        if local.exists():
            skipped.append(f"{tid}: already exists locally")
            continue
        try:
            task = StateStore.from_dict(raw)
        except (KeyError, TypeError, ValueError) as exc:
            raise SessionError(f"{tid}: invalid task record: {exc}") from exc
        if task.state not in TERMINAL and task.state != TaskState.RECEIVED:  # never-started tasks stay queued
            prev = task.state.value
            for k in _RESET_ON_RESUME:
                setattr(task, k, "")
            task.reviews, task.build_evidence, task.test_evidence, task.candidate_files = [], {}, {}, {}
            task.state = TaskState.INTERRUPTED
            task.transitions.append(TransitionRecord(prev, "INTERRUPTED", f"imported from session "
                                                     f"{bundle.integrity_hash[:16]}: resumes with a fresh "
                                                     "baseline and transaction", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())))
        engine.store.save(task)
        imported.append(f"{tid}: {task.state.value}")
    engine.ledger.append("session_imported", {"integrity_hash": bundle.integrity_hash,
                                              "provider_hint": bundle.provider_hint, "imported": imported,
                                              "skipped": skipped})
    return imported, skipped
