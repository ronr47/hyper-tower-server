#!/usr/bin/env python3
"""
tools/ui.py — Zero-dependency ANSI terminal UI primitives for sovereign agent REPL.
Matches desktop/wide terminals cleanly; degrades gracefully when stdout is not a TTY.
"""
import os
import shutil
import sys
import threading
import time

IS_TTY = sys.stdout.isatty() and os.environ.get("NO_COLOR") is None


def _c(code: str, text: str) -> str:
    return f"\033[{code}m{text}\033[0m" if IS_TTY else text


class C:
    BOLD = "1"
    DIM = "2"
    CYAN = "36"
    GREEN = "32"
    YELLOW = "33"
    RED = "31"
    MAGENTA = "35"
    GRAY = "90"

    @staticmethod
    def title(s: str) -> str:
        return _c("1;36", s)

    @staticmethod
    def ok(s: str) -> str:
        return _c("1;32", s)

    @staticmethod
    def warn(s: str) -> str:
        return _c("1;33", s)

    @staticmethod
    def err(s: str) -> str:
        return _c("1;31", s)

    @staticmethod
    def tool(s: str) -> str:
        return _c("1;35", s)

    @staticmethod
    def dim(s: str) -> str:
        return _c("90", s)

    @staticmethod
    def key(s: str) -> str:
        return _c("36", s)


def term_width(default: int = 88) -> int:
    return max(50, min(120, shutil.get_terminal_size((default, 24)).columns))


def rule(label: str = "", char: str = "─") -> str:
    w = term_width()
    if not label:
        return C.dim(char * w)
    pad = max(2, w - len(label) - 4)
    return f"{C.dim(char * 2)} {C.title(label)} {C.dim(char * pad)}"


def banner(ws: str, api_base: str, specsh_ok: bool) -> None:
    w = term_width()
    inner = w - 2
    snap = C.ok("ACTIVE") if specsh_ok else C.warn("MISSING")
    top = C.dim("╭" + "─" * inner + "╮")
    bot = C.dim("╰" + "─" * inner + "╯")
    l1 = f" {C.title('SOVEREIGN AGENT')} {C.dim('│')} local-first REPL {C.dim('│')} {api_base}"
    l2 = f" ws: {C.key(ws)} {C.dim('│')} specsh: {snap}"
    l3 = f" cmds: {C.key('/diff')}  {C.key('/rollback')}  {C.key('/audit')}  {C.key('/clear')}  {C.key('/exit')}"
    print(top)
    print(l1)
    print(l2)
    print(l3)
    print(bot)


def prompt_str(ws_name: str, turn: int) -> str:
    return f"{C.dim('[')}{C.title(ws_name)}{C.dim(f':{turn}]')} {C.ok('❯')} "


def tool_header(step: int, name: str, summary: str) -> None:
    print(f"\n{C.dim(f'[{step}]')} {C.tool(name)} {C.dim(summary)}", file=sys.stderr)


def tool_result(ok: bool, preview: str, elapsed_ms: int) -> None:
    badge = C.ok("OK") if ok else C.err("ERR")
    line = preview.replace("\n", " ⏎ ")
    max_len = max(30, term_width() - 22)
    if len(line) > max_len:
        line = line[: max_len - 1] + "…"
    print(f"    {C.dim('╰─')} {badge} {C.dim(f'({elapsed_ms}ms)')} {line}", file=sys.stderr)


def approve_prompt(cmd: str) -> bool:
    print(f"    {C.dim('├─')} {C.warn('EXEC')} {cmd}", file=sys.stderr)
    ans = input(f"    {C.dim('╰─')} approve? [{C.ok('y')}/{C.dim('N')}]: ").strip().lower()
    return ans == "y"


def footer_metrics(prompt_tok: int, gen_tok: int, tok_s: float) -> None:
    print(
        C.dim(f"  ── {prompt_tok} in · {gen_tok} out · {tok_s:.1f} tok/s"),
        file=sys.stderr,
    )


class Spinner:
    FRAMES = ("⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏")

    def __init__(self, label: str = "thinking") -> None:
        self.label = label
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self) -> None:
        i = 0
        while not self._stop.is_set():
            f = self.FRAMES[i % len(self.FRAMES)]
            sys.stderr.write(f"\r{C.tool(f)} {C.dim(self.label)}")
            sys.stderr.flush()
            i += 1
            time.sleep(0.08)

    def __enter__(self) -> "Spinner":
        if IS_TTY:
            self._thread.start()
        return self

    def __exit__(self, *_: object) -> None:
        if IS_TTY:
            self._stop.set()
            self._thread.join(timeout=0.5)
            sys.stderr.write("\r\033[K")
            sys.stderr.flush()
