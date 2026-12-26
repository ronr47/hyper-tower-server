"""Linum terminal cockpit (L00): keyboard-first curses UI over real runtime state, plus headless output.

Keys: F1-F8 (or 1-8) panes | j/k PgDn/PgUp scroll | [ ] select task | n new task | r run/resume |
c cancel | o open scope file (F2) | a approve | x reject+rollback | q quit.
The engine runs on a worker thread so the UI stays live; every pane renders only observed state.
"""

from __future__ import annotations

import curses
import threading
from typing import Any, Callable, Dict, List, Optional

from . import panes
from .telemetry import Telemetry

_COLORS = {"head": (curses.COLOR_CYAN, curses.A_BOLD), "ok": (curses.COLOR_GREEN, 0), "bad": (curses.COLOR_RED, 0),
           "warn": (curses.COLOR_YELLOW, 0), "add": (curses.COLOR_GREEN, 0), "del": (curses.COLOR_RED, 0),
           "hunk": (curses.COLOR_MAGENTA, 0), "kw": (curses.COLOR_BLUE, curses.A_BOLD),
           "str": (curses.COLOR_YELLOW, 0), "com": (curses.COLOR_WHITE, curses.A_DIM), "dim": (curses.COLOR_WHITE, curses.A_DIM)}


def render(engine: Any, pane: int, tel: Dict[str, str], sel: int = 0, opened: Optional[str] = None) -> List[panes.Line]:
    tasks = [engine.store.load(t) for t in engine.store.list_ids()]
    task = tasks[min(sel, len(tasks) - 1)] if tasks else None
    fns: List[Callable[[], List[panes.Line]]] = [
        lambda: panes.agents(engine), lambda: panes.source(engine, task, opened), lambda: panes.diff(engine, task),
        lambda: panes.ledger(engine), lambda: panes.telemetry(engine, tel), lambda: panes.queue(engine, tasks, sel),
        lambda: panes.snapshots(engine, task), lambda: panes.approval(engine, task)]
    return fns[pane]()


def headless(engine: Any, width: int = 120) -> str:
    """Every pane as plain text (no terminal needed): for SSH, logs and CI."""
    tel = Telemetry().snapshot()
    out: List[str] = []
    for i, (key, name) in enumerate(panes.PANES):
        out.append(f"===== {key} {name} " + "=" * max(0, width - len(key) - len(name) - 8))
        out += [text[:width] for _, text in render(engine, i, tel)][:60]
    return "\n".join(out)


class Cockpit:
    def __init__(self, engine: Any) -> None:
        self.e, self.tel = engine, Telemetry()
        self.pane, self.scroll, self.sel = 0, 0, 0
        self.opened: Optional[str] = None
        self.status = "ready"
        self.worker: Optional[threading.Thread] = None
        self.tel_cache: Dict[str, str] = self.tel.snapshot()
        self.attrs: Dict[str, int] = {}

    def task(self) -> Any:
        ids = self.e.store.list_ids()
        return self.e.store.load(ids[min(self.sel, len(ids) - 1)]) if ids else None

    def _bg(self, label: str, fn: Callable[[], object]) -> None:
        if self.worker and self.worker.is_alive():
            self.status = "busy: a task is already running"
            return

        def wrap() -> None:
            try:
                fn()
                self.status = f"{label}: done"
            except Exception as exc:  # surfaced in the status line, never swallowed
                self.status = f"{label}: {exc.__class__.__name__}: {exc}"
        self.e.cancel_event.clear()
        self.worker = threading.Thread(target=wrap, daemon=True)
        self.worker.start()
        self.status = f"{label}: running"

    def draw(self, scr: Any) -> None:
        scr.erase()
        h, w = scr.getmaxyx()
        t = self.tel_cache
        head = f" LINUM | cpu {t['cpu']} ram {t['ram']} | {self.status}"
        scr.addnstr(0, 0, head.ljust(w - 1), w - 1, curses.A_REVERSE)
        tabs = " ".join((f"<{k} {n.upper()}>" if i == self.pane else f"{k} {n}") if w >= 90 else
                        (f"<{k}>" if i == self.pane else k) for i, (k, n) in enumerate(panes.PANES))
        scr.addnstr(1, 0, tabs, w - 1)
        body = render(self.e, self.pane, self.tel_cache, self.sel, self.opened)
        self.scroll = max(0, min(self.scroll, max(0, len(body) - (h - 3))))
        for i, (style, text) in enumerate(body[self.scroll:self.scroll + h - 3]):
            scr.addnstr(i + 2, 0, text, w - 1, self.attrs.get(style, 0))
        scr.refresh()

    def prompt(self, scr: Any, label: str) -> str:
        curses.echo()
        h, w = scr.getmaxyx()
        scr.addnstr(h - 1, 0, label.ljust(w - 1), w - 1, curses.A_BOLD)
        val = scr.getstr(h - 1, min(len(label), w - 2), 500).decode("utf-8", "replace")
        curses.noecho()
        return val.strip()

    def handle(self, scr: Any, ch: int) -> bool:
        fkeys = {getattr(curses, f"KEY_F{i}"): i - 1 for i in range(1, 9)}
        key = chr(ch) if 0 <= ch < 256 else ""
        t = self.task()
        if key == "q":
            return False
        if ch in fkeys or key in "12345678" and key:
            self.pane, self.scroll = fkeys.get(ch, int(key or 1) - 1), 0
        elif key in ("j", "k") or ch in (curses.KEY_NPAGE, curses.KEY_PPAGE):
            self.scroll += {"j": 1, "k": -1}.get(key, 20 if ch == curses.KEY_NPAGE else -20)
        elif key in ("[", "]"):
            self.sel, self.opened = max(0, self.sel + (1 if key == "]" else -1)), None
        elif key == "o" and t and t.target_paths:
            self.opened = None if self.opened else t.target_paths[0]
        elif key == "n":
            title, req = self.prompt(scr, "title: "), self.prompt(scr, "requirement: ")
            scope = self.prompt(scr, "scope (comma paths, empty = infer from requirement): ")
            if title and req:
                try:
                    nt = self.e.create_task(title, req, [s.strip() for s in scope.split(",") if s.strip()])
                    self.status = f"created {nt.task_id} scope={nt.target_paths} contract={nt.contract_hash[:12]}"
                except ValueError as exc:  # IntentValidationError: shown, nothing persisted
                    self.status = f"intent rejected: {exc}"
        elif key == "r" and t:
            self._bg(f"run {t.task_id}", lambda: self.e.run(t.task_id))
        elif key == "c":
            self.e.cancel_event.set()
            self.status = "cancel requested"
        elif key == "a" and t and self.prompt(scr, f"type APPROVE to promote {t.candidate_hash[:12]}: ") == "APPROVE":
            self._bg("approve", lambda: self.e.approve(t.task_id, "cockpit-operator", t.candidate_hash))
        elif key == "x" and t:
            self._bg("reject", lambda: self.e.reject(t.task_id, "cockpit-operator"))
        return True

    def loop(self, scr: Any) -> None:
        curses.curs_set(0)
        if curses.has_colors():
            curses.start_color()
            curses.use_default_colors()
            for n, (style, (fg, extra)) in enumerate(_COLORS.items(), 1):
                curses.init_pair(n, fg, -1)
                self.attrs[style] = curses.color_pair(n) | extra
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


def launch(engine: Any) -> None:
    curses.wrapper(Cockpit(engine).loop)
