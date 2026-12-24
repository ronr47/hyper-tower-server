"""L12 operator approval and promotion gate, and operator rejection (verified rollback).

Promotion happens only for the exact candidate the operator names, after the baseline, the staged
bytes, the deterministic gates and the candidate manifest all re-check. A failed post-commit check
restores the verified baseline from the snapshot; COMMITTED is recorded only after promotion verifies.
"""

from __future__ import annotations

import json
import os
from typing import Any

from . import gates
from .fsm import transition_task
from .models import TaskRecord, TaskState


def approve(e: Any, task_id: str, operator: str, candidate_hash: str) -> TaskRecord:
    """L12: promote only the exact candidate the operator named, after every binding re-checks."""
    task = e.store.load(task_id)
    if task.state != TaskState.AWAITING_OPERATOR_APPROVAL:
        raise RuntimeError(f"{task_id} is {task.state.value}, not awaiting approval")
    if candidate_hash != task.candidate_hash:
        raise RuntimeError("approval names a different candidate hash; refusing")
    txn = e._txn(task)
    if txn.baseline(task.baseline_files) != task.baseline_files:
        return e._refuse(task, TaskState.BLOCKED, "repository scope changed since baseline")
    try:
        files = txn.read_staged(task.candidate_files)
    except (ValueError, OSError) as exc:
        return e._refuse(task, TaskState.FAILED, f"staged candidate unverifiable: {exc}")
    findings = gates.candidate_findings(e.settings.repo_root, task.target_paths, files)
    if findings:
        task.security_findings = findings
        return e._refuse(task, TaskState.BLOCKED, f"deterministic gate at promotion: {'; '.join(findings)}")
    problems = gates.manifest_problems(task)
    if problems or gates.manifest_hash(task) != task.candidate_manifest_hash:
        why = "; ".join(problems) or "manifest hash changed since review"
        return e._refuse(task, TaskState.BLOCKED, f"candidate manifest invalid: {why}")
    rec = {"task_id": task_id, "transaction_id": task.transaction_id, "operator": operator,
           "candidate_hash": candidate_hash, "manifest_hash": task.candidate_manifest_hash}
    path = e.settings.approvals_dir / f"{task_id}.json"
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        json.dump(rec, fh)
    e.ledger.append("operator_approval", rec)
    res = txn.promote(task.branch_id + "-promote", files, task.candidate_files, task.baseline_files)
    e.ledger.append("promotion", {"task_id": task_id, "transaction_id": task.transaction_id,
                                     "exit_code": res.exit_code, "report": res.report,
                                     "stderr_tail": res.stderr[-2000:]})
    if res.ok:
        task.operator_approved = True
        dis = e.specsh.discard(task.branch_id)  # the build/test branch is spent once promoted
        gone = not (e.specsh.branch_base / task.branch_id).exists()
        e.ledger.append("branch_cleanup", {"task_id": task_id, "branch": task.branch_id,
                                              "discard_exit": dis.exit_code, "branch_gone": gone})
        return e._refuse(task, TaskState.COMMITTED,
                            "operator approved; specsh --commit applied; post-promotion sha256 verified; "
                            f"exec branch cleaned={gone}")
    if res.report.get("repo_mutated"):
        task.rollback_verified = bool(res.report.get("baseline_restored"))
        e.ledger.append("promotion_restore", {"task_id": task_id, "restored": task.rollback_verified,
                                                 "detail": res.report.get("detail")})
        return e._refuse(task, TaskState.FAILED, f"promotion failed after commit (exit {res.exit_code}): "
                                                    f"{res.report.get('detail')}")
    reason = "sandbox unavailable" if not res.sandbox_ok else f"promotion failed exit={res.exit_code}"
    return e._refuse(task, TaskState.BLOCKED if not res.sandbox_ok else TaskState.FAILED, reason)

def reject(e: Any, task_id: str, operator: str) -> TaskRecord:
    task = e.store.load(task_id)
    res, verified, detail = e._txn(task).rollback(task.branch_id, task.baseline_files)
    task.rollback_verified = verified
    e.ledger.append("rollback", {"task_id": task_id, "operator": operator, "verified": verified,
                                    "detail": detail, "exit_code": res.exit_code})
    if verified:
        transition_task(e.store, task, TaskState.ROLLED_BACK, f"operator {operator} rejected; {detail}")
    else:
        e.store.save(task)
    return task
