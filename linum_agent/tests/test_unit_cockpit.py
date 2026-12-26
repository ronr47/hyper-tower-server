"""Cockpit tests (L00): every F1-F8 pane renders real state from a fixture run; highlighting styles;
headless output; F-key mapping; narrow-terminal drawing through a fake screen."""

from __future__ import annotations

import curses

from linum_agent import panes
from linum_agent.cockpit import Cockpit, headless, render
from linum_agent.models import ALL_AGENTS

from .test_unit import EngineCase


class FakeScreen:
    def __init__(self, h: int, w: int) -> None:
        self.h, self.w, self.lines = h, w, {}

    def getmaxyx(self):
        return self.h, self.w

    def erase(self) -> None:
        self.lines = {}

    def addnstr(self, y, x, text, n, attr=0) -> None:
        assert 0 <= y < self.h and len(text[:n]) < self.w, (y, len(text[:n]))
        self.lines[y] = text[:n]

    def refresh(self) -> None:
        pass


class CockpitTests(EngineCase):
    def test_all_panes_render_real_state(self) -> None:
        eng = self.engine()
        t = eng.run(eng.create_task("fix add", "fix add", ["calc.py"]).task_id)
        tel = {"cpu": "1%", "ram": "1/2 GiB", "gpu": "UNKNOWN"}
        text = {i: "\n".join(x for _, x in render(eng, i, tel)) for i in range(8)}
        styles = {i: {s for s, _ in render(eng, i, tel)} for i in range(8)}
        for a in ALL_AGENTS:
            self.assertIn(a.value, text[0])
        self.assertIn("separate inference passes on one shared model", text[0])
        self.assertIn("* calc.py", text[1])
        self.assertIn("+    return a + b", text[2])
        self.assertTrue({"add", "del", "hunk"} <= styles[2])
        self.assertIn("chain ok=True", text[3])
        self.assertIn("candidate_manifest", text[3])
        self.assertIn("ctx=16384 slots=1", text[4])
        self.assertIn(t.task_id, text[5])
        self.assertIn(f"sha256={t.snapshot_hash}", text[6])
        self.assertIn("manifest complete", text[7])
        self.assertIn("[a] approve", text[7])
        opened = render(eng, 1, tel, 0, "calc.py")
        self.assertIn(("kw", "    1 def add(a, b):"), opened)
        self.assertEqual(render(eng, 1, tel, 0, ".env")[0][0], "bad", "read policy applies in the cockpit")

    def test_headless_and_empty_engine(self) -> None:
        eng = self.engine()
        out = headless(eng, width=80)
        for key, name in panes.PANES:
            self.assertIn(f"===== {key} {name}", out)
        self.assertIn("NOT ADMITTED", out)
        self.assertIn("(no tasks", out)
        self.assertTrue(all(len(line) <= 80 for line in out.splitlines()))

    def test_keys_and_narrow_terminal(self) -> None:
        eng = self.engine()
        eng.run(eng.create_task("fix add", "fix add", ["calc.py"]).task_id)
        c = Cockpit(eng)
        for ch, pane in ((curses.KEY_F3, 2), (ord("8"), 7), (curses.KEY_F1, 0), (ord("5"), 4)):
            self.assertTrue(c.handle(None, ch))
            self.assertEqual(c.pane, pane)
        self.assertFalse(c.handle(None, ord("q")))
        for pane in range(8):
            c.pane = pane
            scr = FakeScreen(12, 40)
            c.draw(scr)
            self.assertIn("<F", scr.lines[1])
