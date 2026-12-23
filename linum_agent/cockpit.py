"""Linum terminal cockpit (curses). The engine runs on a worker thread so the UI stays live.

Keys: 1-9,0 select pane | j/k scroll | n new task (prompt) | r run/resume selected task |
c cancel running task | a approve | x reject+rollback | [/] select task | q quit.
"""

from __future__ import annotations

import curses
import threading
from typing import Callable, Dict, List, Optional

from .ledger import AuditLedger
from .models import ALL_AGENTS, TaskRecord
from .telemetry import UNKNOWN, Telemetry

PANES = ["agents", "queue", "repo", "source", "tools", "diff", "txn", "reviews", "ledger", "help"]


class Cockpit:
    def __init__(self, engine) -> None:
        self.e = engine
        self.tel = Telemetry()
        self.pane, self.scroll, self.sel = 0, 0, 0
        self.status = "ready"
        self.worker: Optional[threading.Thread] = None
        self.tel_cache: Dict[str, str] = self.tel.snapshot()

    def tasks(self) -> List[TaskRecord]:
        return [self.e.store.load(t) for t in self.e.store.list_ids()]

    def task(self) -> Optional[TaskRecord]:
        ts = self.tasks()
        return ts[min(self.sel, len(ts) - 1)] if ts else None

    def _bg(self, label: str, fn: Callable[[], object]) -> None:
        if self.worker and self.worker.is_alive():
            self.status = "busy: a task is already running"
            return

        def wrap() -> None:
            try:
                fn()
                self.status = f"{label}: done"
            except Exception as exc:  # surfaced in the status line, never swallowed silently
                self.status = f"{label}: {exc.__class__.__name__}: {exc}"
        self.e.cancel_event.clear()
        self.worker = threading.Thread(target=wrap, daemon=True)
        self.worker.start()
        self.status = f"{label}: running"

    def lines(self) -> List[str]:
        t, name = self.task(), PANES[self.pane]
        if name == "agents":
            out = []
            for a in ALL_AGENTS:
                ag = self.e.agents.get(a)
                if ag is None:
                    out.append(f"{a.value:18} NOT ADMITTED")
                    continue
                last = ag.state.last
                out.append(f"{a.value:18} {ag.state.status:9} model={ag.model.model_id} calls={ag.state.calls} "
                           f"tok={ag.state.completion_tokens} "
                           f"tps={last.throughput_tok_s if last and last.throughput_tok_s else UNKNOWN} "
                           f"lat={f'{last.latency_ms:.0f}ms' if last else UNKNOWN}")
                live = " ".join(self.e.streams.get(a.value, "").split())
                if live:
                    out.append(f"    > {live[-200:]}")
            out.append("(all six roles are separate inference passes on one shared model)"
                       if len({str(ag.model) for ag in self.e.agents.values()}) == 1 and self.e.agents else "")
            return out
        if name == "queue":
            g = self.e.gate.snapshot() if self.e.gate else {"slots": UNKNOWN}
            return [f"gate: {g}"] + [f"{'>' if i == self.sel else ' '} {x.task_id} {x.state.value:26} {x.title}"
                                     for i, x in enumerate(self.tasks())]
        if name == "repo":
            from .policy import iter_repo_files
            files, trunc = iter_repo_files(self.e.settings.repo_root, limit=2000)
            return files + (["[truncated]"] if trunc else [])
        if name == "source" and t:
            out = []
            for rel in t.target_paths:
                p = self.e.settings.repo_root / rel
                out.append(f"== {rel}")
                out.extend(p.read_text(encoding="utf-8", errors="replace").splitlines() if p.is_file() else ["(absent)"])
            return out
        if name == "tools":
            return [f"{ev}" for ev in list(self.e.events)[-60:]]
        if name == "diff" and t:
            import difflib
            out: List[str] = []
            staged = self.e.settings.staging_dir / t.task_id / "candidate"
            for rel in sorted(t.candidate_files):
                old = (self.e.settings.repo_root / rel)
                a = old.read_text(errors="replace").splitlines() if old.is_file() else []
                b = (staged / rel).read_text(errors="replace").splitlines() if (staged / rel).is_file() else []
                out.extend(difflib.unified_diff(a, b, f"a/{rel}", f"b/{rel}", lineterm=""))
            return out or ["(no candidate)"]
        if name == "txn" and t:
            return [f"state={t.state.value} branch={t.branch_id} repair={t.repair_round}/{t.max_repair_rounds}",
                    f"baseline={t.baseline_hash} candidate={t.candidate_hash}",
                    f"snapshot_verified={t.snapshot_verified} rollback_verified={t.rollback_verified}",
                    f"approved={t.operator_approved} reason={t.blocked_reason}"] + \
                   [f"{x.timestamp} {x.from_state}->{x.to_state}: {x.reason}" for x in t.transitions]
        if name == "reviews" and t:
            return [f"{r.reviewer.value:18} {r.verdict.value:5} cand={r.candidate_hash[:12]} "
                    f"{'; '.join(r.material_objections)[:160]}" for r in t.reviews] or ["(no reviews)"]
        if name == "ledger":
            ok, n, err = AuditLedger.verify(self.e.ledger.ledger_path)
            return [f"chain_ok={ok} entries={n} err={err}"] + \
                   [f"{x.get('seq')} {x.get('event_type')} {str(x.get('payload'))[:200]}" for x in self.e.ledger.entries(300)]
        return __doc__.splitlines() if name == "help" else ["(select a task)"]

    def draw(self, scr) -> None:
        scr.erase()
        h, w = scr.getmaxyx()
        tel = self.tel_cache
        head = f" LINUM COCKPIT | cpu={tel['cpu']} ram={tel['ram']} gpu={tel['gpu']} | {self.status}"
        scr.addnstr(0, 0, head, w - 1, curses.A_REVERSE)
        tabs = " ".join(f"[{(i + 1) % 10}]{p}" if i != self.pane else f"<{(i + 1) % 10}:{p.upper()}>"
                        for i, p in enumerate(PANES))
        scr.addnstr(1, 0, tabs, w - 1)
        body = self.lines()
        self.scroll = max(0, min(self.scroll, max(0, len(body) - (h - 3))))
        for i, line in enumerate(body[self.scroll:self.scroll + h - 3]):
            scr.addnstr(i + 2, 0, line, w - 1)
        scr.refresh()

    def prompt(self, scr, label: str) -> str:
        curses.echo()
        h, w = scr.getmaxyx()
        scr.addnstr(h - 1, 0, label.ljust(w - 1), w - 1, curses.A_BOLD)
        val = scr.getstr(h - 1, len(label), 500).decode("utf-8", "replace")
        curses.noecho()
        return val.strip()

    def handle(self, scr, ch: int) -> bool:
        key = chr(ch) if 0 <= ch < 256 else ""
        t = self.task()
        if key == "q":
            return False
        if key.isdigit():
            self.pane, self.scroll = (int(key) - 1) % 10, 0
        elif key in "jk":
            self.scroll += 1 if key == "j" else -1
        elif key in "[]":
            self.sel = max(0, self.sel + (1 if key == "]" else -1))
        elif key == "n":
            title, scope = self.prompt(scr, "title: "), self.prompt(scr, "scope (comma paths): ")
            req = self.prompt(scr, "requirement: ")
            if title and scope and req:
                self.e.create_task(title, req, [s.strip() for s in scope.split(",") if s.strip()])
        elif key == "r" and t:
            self._bg(f"run {t.task_id}", lambda: self.e.run(t.task_id))
        elif key == "c":
            self.e.cancel_event.set()
            self.status = "cancel requested"
        elif key == "a" and t:
            if self.prompt(scr, f"type APPROVE to promote {t.candidate_hash[:12]}: ") == "APPROVE":
                self._bg("approve", lambda: self.e.approve(t.task_id, "cockpit-operator", t.candidate_hash))
        elif key == "x" and t:
            self._bg("reject", lambda: self.e.reject(t.task_id, "cockpit-operator"))
        return True

    def loop(self, scr) -> None:
        curses.curs_set(0)
        scr.timeout(250)
        ticks = 0
        while True:
            ticks += 1
            if ticks % 8 == 0:
                self.tel_cache = self.tel.snapshot()
            self.draw(scr)
            ch = scr.getch()
            if ch != -1 and not self.handle(scr, ch):
                break


def launch(engine) -> None:
    curses.wrapper(Cockpit(engine).loop)
