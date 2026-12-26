"""Cockpit pane renderers (L00). Pure functions: engine state -> list of (style, text) lines.

They read only real runtime state (task store, ledger, engine events and streams, /proc, sysfs) and
print UNKNOWN where a value is not available. The curses cockpit and `--headless` both use them.
"""

from __future__ import annotations

import difflib
import re
from pathlib import Path
from typing import Any, List, Optional, Tuple

from .ledger import AuditLedger
from .models import ALL_AGENTS
from .policy import MAX_FILE_BYTES, ScopeViolation, iter_repo_files, resolve_for_read
from .telemetry import UNKNOWN

Line = Tuple[str, str]  # (style, text); styles: head dim ok bad warn add del hunk kw str com text
PANES = [("F1", "Agents"), ("F2", "Source"), ("F3", "Diff"), ("F4", "Ledger"), ("F5", "Telemetry"),
         ("F6", "Queue"), ("F7", "Snapshots"), ("F8", "Approval")]
_KW = {".py": r"\b(def|class|return|if|elif|else|for|while|import|from|as|with|try|except|raise|yield|lambda|None|True|False|and|or|not|in|is)\b",
       ".rs": r"\b(fn|let|mut|pub|struct|enum|impl|trait|use|mod|match|if|else|for|while|loop|return|unsafe|where|Self|self|crate)\b",
       ".c": r"\b(int|char|void|struct|static|const|return|if|else|for|while|unsigned|typedef|sizeof|switch|case)\b"}
_KW[".h"] = _KW[".c"]
_STATE_STYLE = {"COMMITTED": "ok", "AWAITING_OPERATOR_APPROVAL": "warn", "FAILED": "bad", "DENIED": "bad",
                "BLOCKED": "bad", "ROLLED_BACK": "dim", "INTERRUPTED": "warn"}


def highlight(path: str, text: str, limit: int = 2000) -> List[Line]:
    """Line-level syntax styling: comments, then keyword- or string-bearing lines."""
    suffix = Path(path).suffix
    kw = re.compile(_KW[suffix]) if suffix in _KW else None
    com = "#" if suffix in (".py", ".sh", ".toml") else "//"
    out: List[Line] = []
    for n, line in enumerate(text.splitlines()[:limit], 1):
        s = line.lstrip()
        style = "com" if s.startswith(com) else "kw" if kw and kw.search(line) else \
            "str" if ('"' in line or "'" in line) else "text"
        out.append((style, f"{n:5} {line}"))
    return out


def agents(e: Any) -> List[Line]:
    out: List[Line] = [("head", "AGENT              STATUS    MODEL        CALLS  TOK   TOK/S   LATENCY")]
    for a in ALL_AGENTS:
        ag = e.agents.get(a)
        if ag is None:
            out.append(("dim", f"{a.value:18} NOT ADMITTED (run a task or `doctor`)"))
            continue
        last = ag.state.last
        tps = f"{last.throughput_tok_s:.2f}" if last and last.throughput_tok_s else UNKNOWN
        lat = f"{last.latency_ms:.0f}ms" if last else UNKNOWN
        style = "warn" if ag.state.status == "INFERRING" else "bad" if ag.state.status == "ERROR" else "text"
        out.append((style, f"{a.value:18} {ag.state.status:9} {ag.model.model_id:12} {ag.state.calls:5}  "
                           f"{ag.state.completion_tokens:<5} {tps:7} {lat}"))
        live = " ".join(e.streams.get(a.value, "").split())
        if live:
            out.append(("str", f"   > {live[-240:]}"))
    if e.agents and len({str(ag.model) for ag in e.agents.values()}) == 1:
        out.append(("dim", "all six roles are separate inference passes on one shared model"))
    return out


def source(e: Any, task: Any, selected: Optional[str] = None) -> List[Line]:
    root = e.settings.repo_root
    if selected:
        try:
            p = resolve_for_read(root, selected)
        except ScopeViolation as exc:
            return [("bad", str(exc))]
        if not p.is_file() or p.stat().st_size > MAX_FILE_BYTES:
            return [("bad", f"not a readable file (or > {MAX_FILE_BYTES} bytes): {selected}")]
        return [("head", f"== {selected}")] + highlight(selected, p.read_text(encoding="utf-8", errors="replace"))
    files, trunc = iter_repo_files(root, limit=2000)
    scope = set(task.target_paths) if task else set()
    out: List[Line] = [("head", f"{root.name}: {len(files)} files{' (truncated)' if trunc else ''}; "
                                "[o] open the task scope file, scope marked *")]
    out += [("warn" if f in scope else "text", f"{'*' if f in scope else ' '} {f}") for f in files]
    return out


def diff(e: Any, task: Any) -> List[Line]:
    if not task or not task.candidate_files:
        return [("dim", "(no candidate for the selected task)")]
    staged = e.settings.staging_dir / task.task_id / "candidate"
    out: List[Line] = [("head", f"candidate {task.candidate_hash}  vs baseline {task.baseline_hash[:16]}")]
    for rel in sorted(task.candidate_files):
        old, new = e.settings.repo_root / rel, staged / rel
        a = old.read_text(errors="replace").splitlines() if old.is_file() else []
        b = new.read_text(errors="replace").splitlines() if new.is_file() else []
        for ln in difflib.unified_diff(a, b, f"a/{rel}", f"b/{rel}", lineterm=""):
            style = "hunk" if ln.startswith("@@") else "add" if ln.startswith("+") else \
                "del" if ln.startswith("-") else "text"
            out.append((style, ln))
    return out


def ledger(e: Any) -> List[Line]:
    ok, n, err = AuditLedger.verify(e.ledger.ledger_path)
    out: List[Line] = [("ok" if ok else "bad", f"chain ok={ok} entries={n} err={err}")]
    for x in reversed(e.ledger.entries(300)):
        kind = x.get("event_type", "")
        style = "bad" if "error" in kind or kind == "security_gate" else "warn" if kind in (
            "operator_approval", "promotion", "rollback", "candidate_manifest") else "text"
        out.append((style, f"{x.get('seq'):>5} {kind:22} {str(x.get('payload'))[:200]}"))
    return out


def telemetry(e: Any, tel: dict) -> List[Line]:
    out: List[Line] = [("head", "HOST"), ("text", f"cpu {tel.get('cpu', UNKNOWN)}   ram {tel.get('ram', UNKNOWN)}"),
                       ("text", f"gpu {tel.get('gpu', UNKNOWN)}"), ("head", "INFERENCE")]
    for key, dec in e.admissions.items():
        f = dec.facts
        out.append(("ok" if dec.passed else "bad", f"{key} admitted={dec.passed}"))
        out.append(("text", f"  ctx={f.context_capacity if f else UNKNOWN} slots={f.total_slots if f else UNKNOWN} "
                            f"n_ctx_train={(f.n_ctx_train if f else None) or UNKNOWN}"))
    if not e.admissions:
        out.append(("dim", "not probed yet (run a task or `doctor`)"))
    g = e.gate.snapshot() if e.gate else None
    out.append(("text", f"gate {g if g else UNKNOWN}"))
    return out


def queue(e: Any, tasks: List[Any], sel: int) -> List[Line]:
    out: List[Line] = [("head", "   TASK               STATE                       REPAIR  TITLE")]
    for i, t in enumerate(tasks):
        out.append((_STATE_STYLE.get(t.state.value, "text"),
                    f"{'>' if i == sel else ' '}  {t.task_id:18} {t.state.value:27} {t.repair_round}/{t.max_repair_rounds}"
                    f"     {t.title[:60]}"))
    return out if tasks else out + [("dim", "(no tasks; [n] creates one)")]


def snapshots(e: Any, task: Any) -> List[Line]:
    out: List[Line] = [("head", "SNAPSHOT IMAGES (HTLFS.02)")]
    for img in sorted(e.settings.snapshots_dir.glob("*.ll")):
        out.append(("text", f"{img.name:30} {img.stat().st_size:>9} bytes"))
    if task:
        out += [("head", f"selected {task.task_id}"),
                ("ok" if task.snapshot_verified else "warn", f"verified={task.snapshot_verified} "
                                                              f"sha256={task.snapshot_hash or UNKNOWN}"),
                ("text", f"receipt: {task.snapshot_receipt or '(none)'}"),
                ("ok" if task.rollback_verified else "dim", f"rollback_verified={task.rollback_verified}")]
    return out


def approval(e: Any, task: Any) -> List[Line]:
    if not task:
        return [("dim", "(select a task in F6)")]
    from .gates import manifest, manifest_problems
    out: List[Line] = [("head", f"{task.task_id} {task.state.value}"), ("text", f"contract {task.contract_hash}"),
                       ("text", f"manifest {task.candidate_manifest_hash or '(none)'}")]
    for k, v in manifest(task).items():
        out.append(("dim", f"  {k}: {str(v)[:160]}"))
    probs = manifest_problems(task)
    out.append(("bad" if probs else "ok", "manifest complete" if not probs else f"problems: {'; '.join(probs)}"))
    if task.state.value == "AWAITING_OPERATOR_APPROVAL":
        out.append(("warn", "[a] approve (type APPROVE)   [x] reject + verified rollback"))
    return out
