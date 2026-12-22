#!/usr/bin/env python3
"""
tools/ui.py — Zero-dependency ANSI terminal UI for tools/agent.py.
Aesthetics: OpenCode (square tables, clean blocks) + Claude Code (rounded input/panels, status bar).
Truecolor with automatic 256-color fallback, TTY-aware, zero external deps.
"""
import os
import re
import shutil
import subprocess
import sys
import threading
import time

IS_TTY = sys.stdout.isatty() and os.environ.get("NO_COLOR") is None
TRUECOLOR = os.environ.get("COLORTERM", "").lower() in ("truecolor", "24bit")


def _fg(hex_rgb: str, c256: int) -> str:
    if not IS_TTY:
        return ""
    if TRUECOLOR:
        r, g, b = int(hex_rgb[1:3], 16), int(hex_rgb[3:5], 16), int(hex_rgb[5:7], 16)
        return f"\033[38;2;{r};{g};{b}m"
    return f"\033[38;5;{c256}m"


def _bg(hex_rgb: str, c256: int) -> str:
    if not IS_TTY:
        return ""
    if TRUECOLOR:
        r, g, b = int(hex_rgb[1:3], 16), int(hex_rgb[3:5], 16), int(hex_rgb[5:7], 16)
        return f"\033[48;2;{r};{g};{b}m"
    return f"\033[48;5;{c256}m"


RESET = "\033[0m" if IS_TTY else ""
BOLD = "\033[1m" if IS_TTY else ""


class T:
    """Visual Design System tokens."""
    BORDER = _fg("#4a4a4a", 240)
    ACCENT = _fg("#d97706", 208)
    SUCCESS = _fg("#10b981", 42)
    ERROR = _fg("#ef4444", 196)
    WARNING = _fg("#f59e0b", 214)
    DIM = _fg("#6b7280", 244)
    CYAN = _fg("#38bdf8", 38)
    CODE_BG = _bg("#1e1e2e", 235)
    DIFF_ADD_BG = _bg("#0a2e1a", 22)
    DIFF_DEL_BG = _bg("#2e0a0a", 52)


def _s(color: str, text: str, bold: bool = False, bg: str = "") -> str:
    if not IS_TTY:
        return text
    return f"{bg}{BOLD if bold else ''}{color}{text}{RESET}"


def _vis_len(s: str) -> int:
    return len(re.sub(r"\033\[[0-9;]*m", "", s))


def term_width(default: int = 92) -> int:
    return max(56, min(140, shutil.get_terminal_size((default, 24)).columns))


def git_branch(ws: str) -> str:
    try:
        r = subprocess.run(
            ["git", "rev-parse", "--abbrev-ref", "HEAD"],
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=2,
        )
        return r.stdout.strip() if r.returncode == 0 else "none"
    except Exception:
        return "none"


def render_header(model: str, ws: str, branch: str | None = None) -> None:
    """1. Header banner (shown once on launch)."""
    w = term_width()
    br = branch if branch is not None else git_branch(ws)
    logo_1 = _s(T.ACCENT, "╔═╗╔═╗╦  ╦╔═╗╦═╗╔═╗╦╔═╗╔╗╔", bold=True)
    logo_2 = _s(T.ACCENT, "╚═╗║ ║╚╗╔╝║╣ ╠╦╝║╣ ║║ ╦║║║", bold=True)
    meta = _s(T.DIM, f"{model}  │  {ws}  │  branch:{br}")
    rule = _s(T.DIM, "─" * w)
    print(logo_1)
    print(logo_2)
    print(meta)
    print(rule)


def render_user(text: str) -> None:
    """User message: accent ❯, default text, no border."""
    lines = text.splitlines() or [""]
    print(f"\n{_s(T.ACCENT, '❯', bold=True)} {lines[0]}")
    for ln in lines[1:]:
        print(f"  {ln}")


def _fmt_inline_md(line: str) -> str:
    line = re.sub(
        r"\*\*(.+?)\*\*",
        lambda m: f"{BOLD}{m.group(1)}{RESET}" if IS_TTY else m.group(1),
        line,
    )
    line = re.sub(
        r"`([^`]+)`",
        lambda m: _s(T.CYAN, m.group(1), bg=T.CODE_BG),
        line,
    )
    return line


def render_code_block(lang: str, code: str) -> None:
    """Rounded panel (╭─╮ │ ╰─╯) with code-bg."""
    w = term_width()
    inner = w - 4
    tag = f" {lang} " if lang else ""
    top = _s(T.BORDER, f"╭─{tag}" + "─" * max(0, w - 3 - len(tag)) + "╮")
    bot = _s(T.BORDER, "╰" + "─" * (w - 2) + "╯")
    print(top)
    for raw in code.splitlines():
        clipped = raw[:inner]
        pad = " " * max(0, inner - len(clipped))
        line_bg = f"{T.CODE_BG} {clipped}{pad} {RESET}" if IS_TTY else f" {clipped}{pad} "
        print(f"{_s(T.BORDER, '│')}{line_bg}{_s(T.BORDER, '│')}")
    print(bot)


def render_table(headers: list[str], rows: list[list[str]]) -> None:
    """OpenCode-style square table (┌─┐ │ └─┘)."""
    cols = len(headers)
    widths = [len(h) for h in headers]
    for r in rows:
        for i in range(min(cols, len(r))):
            widths[i] = max(widths[i], len(r[i]))

    def hline(left: str, mid: str, right: str) -> str:
        return _s(T.BORDER, left + mid.join("─" * (cw + 2) for cw in widths) + right)

    print(hline("┌", "┬", "┐"))
    hdr = _s(T.BORDER, "│").join(f" {_s(T.ACCENT, headers[i].ljust(widths[i]), bold=True)} " for i in range(cols))
    print(f"{_s(T.BORDER, '│')}{hdr}{_s(T.BORDER, '│')}")
    print(hline("├", "┼", "┤"))
    for r in rows:
        cells = [f" {(r[i] if i < len(r) else '').ljust(widths[i])} " for i in range(cols)]
        print(f"{_s(T.BORDER, '│')}{_s(T.BORDER, '│').join(cells)}{_s(T.BORDER, '│')}")
    print(hline("└", "┴", "┘"))


def render_assistant(text: str) -> None:
    print()
    fence_re = re.compile(r"```([a-zA-Z0-9_+-]*)\n(.*?)```", re.S)
    pos = 0
    for m in fence_re.finditer(text):
        for ln in text[pos : m.start()].splitlines():
            print(f"  {_fmt_inline_md(ln)}" if ln.strip() else "")
        render_code_block(m.group(1), m.group(2).rstrip("\n"))
        pos = m.end()
    for ln in text[pos:].splitlines():
        print(f"  {_fmt_inline_md(ln)}" if ln.strip() else "")


def render_tool_panel(name: str, args: str, body: str, ok: bool, stream=sys.stderr) -> None:
    w = term_width()
    inner = w - 4
    badge = _s(T.SUCCESS, "✓", bold=True) if ok else _s(T.ERROR, "✗", bold=True)
    header_txt = f"⚙ {name}({args})"
    if len(header_txt) > inner - 2:
        header_txt = header_txt[: inner - 3] + "…"
    hdr_pad = " " * max(0, inner - (_vis_len(header_txt) + 2))

    print(_s(T.BORDER, "╭" + "─" * (w - 2) + "╮"), file=stream)
    print(f"{_s(T.BORDER, '│')} {_s(T.CYAN, header_txt)}{hdr_pad} {badge} {_s(T.BORDER, '│')}", file=stream)
    lines = [l for l in body.splitlines() if l.strip()]
    for ln in lines[:12]:
        clipped = f"  {ln}"[:inner]
        print(f"{_s(T.BORDER, '│')} {_s(T.DIM, clipped)}{' ' * max(0, inner - len(clipped))} {_s(T.BORDER, '│')}", file=stream)
    if len(lines) > 12:
        more = f"  … (+{len(lines) - 12} lines)"
        print(f"{_s(T.BORDER, '│')} {_s(T.DIM, more)}{' ' * max(0, inner - len(more))} {_s(T.BORDER, '│')}", file=stream)
    print(_s(T.BORDER, "╰" + "─" * (w - 2) + "╯"), file=stream)


def render_diff(diff_text: str, stream=sys.stdout) -> None:
    w = term_width()
    for ln in diff_text.splitlines():
        padded = ln.ljust(w)[:w]
        if ln.startswith("+") and not ln.startswith("+++"):
            print(_s(T.SUCCESS, padded, bg=T.DIFF_ADD_BG), file=stream)
        elif ln.startswith("-") and not ln.startswith("---"):
            print(_s(T.ERROR, padded, bg=T.DIFF_DEL_BG), file=stream)
        elif ln.startswith("@@"):
            print(_s(T.CYAN, ln), file=stream)
        else:
            print(_s(T.DIM, ln), file=stream)


def render_status_bar(
    model: str,
    ctx_used: str,
    ctx_max: str,
    cost: str,
    branch: str,
    elapsed_s: float,
    spinner: str = "",
    label: str = "",
    stream=sys.stderr,
) -> None:
    w = term_width()
    left = f"model:{model} │ ctx:{ctx_used}/{ctx_max} │ {cost}"
    spin_part = f"{spinner} {label} │ " if spinner else ""
    right = f"{spin_part}branch:{branch} │ ⏱ {elapsed_s:.1f}s"
    gap = max(2, w - len(left) - len(right))
    print(f"{_s(T.DIM, left)}{' ' * gap}{_s(T.DIM, right)}", file=stream)


def read_input(model: str, ctx_used: str, ctx_max: str, cost: str, branch: str, elapsed_s: float) -> str:
    w = term_width()
    print(_s(T.BORDER, "╭" + "─" * (w - 2) + "╮"))
    lines: list[str] = []
    while True:
        prefix = f"{_s(T.BORDER, '│')} {_s(T.ACCENT, '❯' if not lines else '·', bold=True)} "
        chunk = input(prefix)
        if chunk.endswith("\\"):
            lines.append(chunk[:-1])
            continue
        lines.append(chunk)
        break
    print(_s(T.BORDER, "╰" + "─" * (w - 2) + "╯"))
    render_status_bar(model, ctx_used, ctx_max, cost, branch, elapsed_s)
    return "\n".join(lines).strip()


class StatusSpinner:
    FRAMES = ("⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏")

    def __init__(self, label: str = "thinking…", model: str = "qwen3-8b", branch: str = "main") -> None:
        self.label = label
        self.model = model
        self.branch = branch
        self._stop = threading.Event()
        self._t0 = 0.0
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self) -> None:
        i = 0
        while not self._stop.is_set():
            f = self.FRAMES[i % len(self.FRAMES)]
            elapsed = time.monotonic() - self._t0
            txt = f"{_s(T.ACCENT, f)} {_s(T.DIM, self.label)} {_s(T.DIM, f'│ branch:{self.branch} │ ⏱ {elapsed:.1f}s')}"
            sys.stderr.write(f"\r\033[K{txt}")
            sys.stderr.flush()
            i += 1
            time.sleep(0.08)

    def __enter__(self) -> "StatusSpinner":
        self._t0 = time.monotonic()
        if IS_TTY:
            self._thread.start()
        return self

    def __exit__(self, *_: object) -> None:
        if IS_TTY:
            self._stop.set()
            self._thread.join(timeout=0.5)
            sys.stderr.write("\r\033[K")
            sys.stderr.flush()


def approve_prompt(cmd: str) -> bool:
    if not sys.stdin.isatty():
        return False
    try:
        ans = input(f"[approve shell] {cmd} [y/N]: ").strip().lower()
    except EOFError:
        return False
    return ans in ("y", "yes")
