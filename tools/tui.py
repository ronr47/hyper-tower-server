#!/usr/bin/env python3
"""
tools/tui.py — Full-screen OpenCode / Claude Code style sovereign agent TUI.
Zero external dependencies (Python stdlib curses).
Layout:
  - Top bar: mode badge, workspace, model endpoint, specsh status, clock
  - Left/Main pane: scrollable conversation + inline tool cards (Write/Read/Bash)
  - Right sidebar (toggle: Ctrl-B / F2): changed files, ctx meter, live tok/s, commands
  - Bottom composer: rounded input prompt + keybind footer
Keys:
  Enter     send prompt / run slash command
  Ctrl-B    toggle sidebar
  PgUp/Dn   scroll chat history
  Ctrl-L    reset scroll
  Ctrl-C    exit
Slash commands: /diff  /rollback  /audit  /clear  /exit
"""
import curses
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import textwrap
import threading
import time
import urllib.request
from pathlib import Path

API_BASE = os.environ.get("AGENT_API_BASE", "http://127.0.0.1:8420")
MODEL_LABEL = os.environ.get("AGENT_MODEL_LABEL", "auto")
MAX_STEPS = 8
MAX_HISTORY = 12
MAX_TOOL_OUT = 4000
SNAPSHOT_PATH = Path("/tmp/agent_last_good.ll")
SPECSH_BIN = shutil.which("specsh")

TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "write_file",
            "description": "Write complete file contents inside the workspace.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                },
                "required": ["path", "content"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "read_file",
            "description": "Read a file inside the workspace.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "list_dir",
            "description": "List files inside the workspace.",
            "parameters": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
            },
        },
    },
    {
        "type": "function",
        "function": {
            "name": "run_shell",
            "description": "Run a shell command inside the workspace (requires user approval).",
            "parameters": {
                "type": "object",
                "properties": {"cmd": {"type": "string"}},
                "required": ["cmd"],
            },
        },
    },
]


def system_prompt(ws: Path) -> str:
    return (
        f"You are a local-first sovereign coding agent. Workspace: {ws}.\n"
        "RULES:\n"
        "1. ACT WITH TOOLS, NOT TUTORIALS: Use write_file and run_shell directly.\n"
        "2. ALWAYS TEST AFTER WRITING: Immediately run/verify code via run_shell.\n"
        "3. LOCAL-ONLY, ZERO-SAAS: Python stdlib, bash, systemd --user timers only.\n"
        "4. WORKSPACE-SCOPED: Inspect before editing. Be concise and exact."
    )


def resolve_safe(ws: Path, rel: str) -> Path:
    target = (ws / rel).resolve()
    ws_resolved = ws.resolve()
    if target != ws_resolved and ws_resolved not in target.parents:
        raise ValueError(f"path escapes workspace: {rel}")
    return target


def take_snapshot(ws: Path) -> None:
    if not SPECSH_BIN:
        return
    try:
        subprocess.run(
            [SPECSH_BIN, "--snapshot", str(ws), str(SNAPSHOT_PATH)],
            capture_output=True,
            text=True,
            timeout=60,
        )
    except subprocess.TimeoutExpired:
        pass


def rollback_snapshot(ws: Path) -> str:
    if not SPECSH_BIN or not SNAPSHOT_PATH.exists():
        return "[rollback] unavailable"
    try:
        r = subprocess.run(
            [SPECSH_BIN, "--restore", str(SNAPSHOT_PATH), str(ws)],
            capture_output=True,
            text=True,
            timeout=60,
        )
        return f"[rollback] restored {ws}" if r.returncode == 0 else "[rollback] failed"
    except subprocess.TimeoutExpired:
        return "[rollback] timeout"


def trim_messages(messages: list) -> list:
    if len(messages) <= MAX_HISTORY + 1:
        return messages
    return [messages[0]] + messages[-MAX_HISTORY:]


def extract_tool_calls(msg: dict) -> list:
    if msg.get("tool_calls"):
        return msg["tool_calls"]
    content = (msg.get("content") or "").strip()
    m = re.search(r"```(?:json)?\s*([\[{].*[\]}])\s*```", content, re.S)
    raw = m.group(1) if m else (content if content.startswith(("{", "[")) else "")
    if not raw:
        derived = []
        for idx, blk in enumerate(re.finditer(r"```(python|py|bash|sh)\s*\n(.*?)```", content, re.S)):
            lang, body = blk.group(1), blk.group(2).strip()
            if not body:
                continue
            first = body.splitlines()[0].strip()
            if lang in ("python", "py"):
                m_fn = re.match(r"^#\s*([A-Za-z0-9_./-]+\.py)\s*$", first)
                if m_fn:
                    derived.append({
                        "id": f"md_write_{idx}",
                        "type": "function",
                        "function": {
                            "name": "write_file",
                            "arguments": json.dumps({"path": m_fn.group(1), "content": body + "\n"}),
                        },
                    })
            elif lang in ("bash", "sh"):
                m_fn = re.match(r"^#\s*([A-Za-z0-9_./-]+\.sh)\s*$", first)
                if m_fn:
                    derived.append({
                        "id": f"md_write_{idx}",
                        "type": "function",
                        "function": {
                            "name": "write_file",
                            "arguments": json.dumps({"path": m_fn.group(1), "content": body + "\n"}),
                        },
                    })
                else:
                    derived.append({
                        "id": f"md_sh_{idx}",
                        "type": "function",
                        "function": {
                            "name": "run_shell",
                            "arguments": json.dumps({"cmd": body}),
                        },
                    })
        return derived
    try:
        parsed = json.loads(raw)
    except json.JSONDecodeError:
        return []
    if isinstance(parsed, dict):
        parsed = [parsed]
    out = []
    for i, item in enumerate(parsed):
        if isinstance(item, dict) and "name" in item and "arguments" in item:
            args = item["arguments"]
            if not isinstance(args, str):
                args = json.dumps(args)
            out.append({
                "id": f"fallback_{i}",
                "type": "function",
                "function": {"name": item["name"], "arguments": args},
            })
    return out


class App:
    def __init__(self, stdscr: "curses.window", ws: Path) -> None:
        self.scr = stdscr
        self.ws = ws
        self.messages = [{"role": "system", "content": system_prompt(ws)}]
        self.feed: list[tuple[str, str]] = [
            ("sys", f"SOVEREIGN AGENT // {MODEL_LABEL} @ {API_BASE}"),
            ("dim", f"workspace: {ws}  ·  specsh: {'ACTIVE' if SPECSH_BIN else 'OFF'}"),
            ("dim", "commands: /diff  /rollback  /audit  /clear  /exit  ·  Ctrl-B sidebar"),
        ]
        self.buf = ""
        self.scroll = 0
        self.show_sidebar = True
        self.status = "IDLE"
        self.last_tok_s = 0.0
        self.last_in = 0
        self.last_out = 0
        self.files_touched: list[str] = []
        self.lock = threading.Lock()
        self.dirty = True
        self.worker = None
        self.init_colors()

    def init_colors(self) -> None:
        curses.start_color()
        curses.use_default_colors()
        curses.init_pair(1, 208 if curses.COLORS >= 256 else curses.COLOR_YELLOW, -1)
        curses.init_pair(2, 114 if curses.COLORS >= 256 else curses.COLOR_GREEN, -1)
        curses.init_pair(3, 203 if curses.COLORS >= 256 else curses.COLOR_RED, -1)
        curses.init_pair(4, 147 if curses.COLORS >= 256 else curses.COLOR_MAGENTA, -1)
        curses.init_pair(5, 117 if curses.COLORS >= 256 else curses.COLOR_CYAN, -1)
        curses.init_pair(6, 244 if curses.COLORS >= 256 else curses.COLOR_WHITE, -1)
        curses.init_pair(7, curses.COLOR_BLACK, 208 if curses.COLORS >= 256 else curses.COLOR_YELLOW)

    def add(self, kind: str, text: str) -> None:
        with self.lock:
            self.feed.append((kind, text))
            self.scroll = 0

    def append_stream(self, txt: str) -> None:
        with self.lock:
            if self.feed and self.feed[-1][0] == "assistant":
                k, old = self.feed[-1]
                self.feed[-1] = (k, old + txt)
            else:
                self.feed.append(("assistant", txt))
            self.scroll = 0

    def workspace_files(self, limit: int = 10) -> list[str]:
        try:
            items = sorted(p.name + ("/" if p.is_dir() else "") for p in self.ws.iterdir())
            return items[:limit]
        except Exception:
            return []

    def draw(self) -> None:
        self.scr.erase()
        h, w = self.scr.getmaxyx()
        if h < 10 or w < 40:
            self.scr.addstr(0, 0, "Resize terminal (>= 40x10)")
            self.scr.refresh()
            return

        now = datetime.datetime.now().strftime("%H:%M:%S")
        badge = f" {self.status} "
        self.scr.addstr(0, 0, badge, curses.color_pair(7) | curses.A_BOLD)
        hdr = f" sovereign · {self.ws.name} · {MODEL_LABEL} · {'● specsh' if SPECSH_BIN else '○ specsh'}"
        self.scr.addstr(0, len(badge), hdr[: max(0, w - len(badge) - len(now) - 2)], curses.color_pair(6))
        self.scr.addstr(0, max(0, w - len(now) - 1), now, curses.color_pair(5))
        self.scr.addstr(1, 0, "─" * w, curses.color_pair(6))

        composer_h = 4
        body_y = 2
        body_h = h - body_y - composer_h
        sb_w = 28 if (self.show_sidebar and w >= 86) else 0
        main_w = w - sb_w - (1 if sb_w else 0)

        wrapped: list[tuple[int, str]] = []
        with self.lock:
            feed_copy = list(self.feed)

        for kind, raw in feed_copy:
            attr = curses.A_NORMAL
            prefix = ""
            if kind == "user":
                attr = curses.color_pair(1) | curses.A_BOLD
                prefix = "❯ "
            elif kind == "tool_hdr":
                attr = curses.color_pair(4) | curses.A_BOLD
                prefix = "● "
            elif kind == "tool_ok":
                attr = curses.color_pair(2)
                prefix = "  ⎿ "
            elif kind == "tool_err":
                attr = curses.color_pair(3)
                prefix = "  ⎿ "
            elif kind == "sys":
                attr = curses.color_pair(1) | curses.A_BOLD
                prefix = "✻ "
            elif kind == "dim":
                attr = curses.color_pair(6)
                prefix = "  "

            usable = max(10, main_w - len(prefix) - 2)
            for idx, ln in enumerate(raw.splitlines() or [""]):
                p = prefix if idx == 0 else " " * len(prefix)
                chunks = textwrap.wrap(ln, width=usable, replace_whitespace=False) or [""]
                for c_idx, ch in enumerate(chunks):
                    wrapped.append((attr, (p if c_idx == 0 else " " * len(prefix)) + ch))

        max_scroll = max(0, len(wrapped) - body_h)
        self.scroll = min(self.scroll, max_scroll)
        start = max(0, len(wrapped) - body_h - self.scroll)
        visible = wrapped[start : start + body_h]

        for row, (attr, txt) in enumerate(visible):
            try:
                self.scr.addstr(body_y + row, 1, txt[: main_w - 2], attr)
            except curses.error:
                pass

        if sb_w:
            for row in range(body_y, body_y + body_h):
                self.scr.addstr(row, main_w, "│", curses.color_pair(6))
            sx = main_w + 2
            sw = sb_w - 3
            sy = body_y

            def sline(text: str, pair: int = 6, bold: bool = False) -> None:
                nonlocal sy
                if sy >= body_y + body_h:
                    return
                a = curses.color_pair(pair) | (curses.A_BOLD if bold else 0)
                self.scr.addstr(sy, sx, text[:sw], a)
                sy += 1

            sline("CONTEXT", 1, True)
            ctx_n = len(self.messages) - 1
            bar_w = max(8, sw - 8)
            fill = int(bar_w * min(1.0, ctx_n / max(1, MAX_HISTORY)))
            sline(f"[{'█' * fill}{'·' * (bar_w - fill)}] {ctx_n}/{MAX_HISTORY}", 5)
            sline(f"in:{self.last_in} out:{self.last_out}", 6)
            sline(f"speed: {self.last_tok_s:.1f} tok/s", 2 if self.last_tok_s > 0 else 6)
            sy += 1

            sline("FILES", 1, True)
            for fn in self.workspace_files(8):
                mark = "● " if fn in self.files_touched else "  "
                sline(f"{mark}{fn}", 2 if fn in self.files_touched else 6)
            sy += 1

            sline("COMMANDS", 1, True)
            for cmd in ("/diff", "/rollback", "/audit", "/clear", "/exit"):
                sline(cmd, 5)

        cy = h - composer_h
        self.scr.addstr(cy, 0, "╭" + "─" * (w - 2) + "╮", curses.color_pair(6))
        self.scr.addstr(cy + 1, 0, "│", curses.color_pair(6))
        self.scr.addstr(cy + 1, 2, "❯ ", curses.color_pair(1) | curses.A_BOLD)
        max_in = max(1, w - 7)
        shown = self.buf[-max_in:]
        try:
            self.scr.addstr(cy + 1, 4, shown)
        except curses.error:
            pass
        self.scr.addstr(cy + 1, w - 1, "│", curses.color_pair(6))
        self.scr.addstr(cy + 2, 0, "╰" + "─" * (w - 2) + "╯", curses.color_pair(6))
        footer = " Enter send · Ctrl-B sidebar · PgUp/PgDn scroll · Ctrl-L reset · Ctrl-C quit "
        self.scr.addstr(cy + 3, 1, footer[: w - 2], curses.color_pair(6))

        cursor_x = min(w - 2, 4 + len(shown))
        try:
            self.scr.move(cy + 1, cursor_x)
        except curses.error:
            pass
        self.scr.refresh()

    def prompt_approve(self, cmd: str) -> bool:
        self._approve_evt = threading.Event()
        self._approve_ans = False
        self.status = "CONFIRM"
        self.add("tool_err", f"APPROVE? {cmd}  [y/N]")
        self._approve_evt.wait()
        self.status = "RUN" if self._approve_ans else "IDLE"
        return self._approve_ans

    def run_tool(self, name: str, args: dict) -> str:
        if name == "write_file":
            p = resolve_safe(self.ws, args["path"])
            if not self.prompt_approve(f"WRITE {args['path']} ({len(args['content'])} bytes)"):
                return "DENIED by user"
            p.parent.mkdir(parents=True, exist_ok=True)
            content = args["content"]
            p.write_text(content, encoding="utf-8")
            if p.name not in self.files_touched:
                self.files_touched.append(p.name)
            return f"wrote {len(content.encode('utf-8'))} bytes to {args['path']}"
        if name == "read_file":
            p = resolve_safe(self.ws, args["path"])
            return p.read_text(encoding="utf-8", errors="replace") if p.is_file() else "ERROR: not found"
        if name == "list_dir":
            p = resolve_safe(self.ws, args.get("path") or ".")
            return "\n".join(sorted(e.name for e in p.iterdir())) if p.is_dir() else "ERROR: not a dir"
        if name == "run_shell":
            cmd = args["cmd"]
            dangerous = bool(re.search(r"\b(sudo|rm\s+-rf|mkfs|dd|shutdown|reboot|apt\s+upgrade)\b", cmd))
            if dangerous and not self.prompt_approve(cmd):
                return "DENIED by user"
            self.status = "RUN"
            take_snapshot(self.ws)
            r = subprocess.run(["bash", "-c", cmd], cwd=str(self.ws), capture_output=True, text=True, timeout=120)
            out = ((r.stdout or "") + (r.stderr or "")).strip()
            if r.returncode != 0:
                if self.prompt_approve(f"ROLLBACK workspace to snapshot after exit={r.returncode}?"):
                    rb = rollback_snapshot(self.ws)
                else:
                    rb = "[rollback] skipped by user"
                return f"exit={r.returncode}\n{rb}\n{out}".strip()
            return f"exit=0\n{out}".strip()
        return f"ERROR: unknown tool {name}"

    def call_llm(self) -> dict:
        payload = {
            "messages": trim_messages(self.messages),
            "tools": TOOLS,
            "tool_choice": "auto",
            "temperature": 0.1,
            "stream": True,
        }
        req = urllib.request.Request(
            f"{API_BASE}/v1/chat/completions",
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
        )
        content_parts: list[str] = []
        tc_map: dict = {}
        t0 = time.monotonic()
        gen_n = 0
        suppress = False
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                raw_bytes = resp.read()
                text = raw_bytes.decode("utf-8", errors="replace")
                stripped = text.lstrip()
                if stripped.startswith("{"):
                    obj = json.loads(stripped)
                    if obj.get("usage"):
                        u = obj["usage"]
                        self.last_in = u.get("prompt_tokens", self.last_in)
                        self.last_out = u.get("completion_tokens", self.last_out)
                    msg_obj = ((obj.get("choices") or [{}])[0]).get("message") or {}
                    txt = msg_obj.get("content") or ""
                    if txt:
                        content_parts.append(txt)
                        gen_n = max(1, len(txt.split()))
                        if not txt.lstrip().startswith(("[", "{", "`")):
                            self.append_stream(txt)
                    for idx, tc in enumerate(msg_obj.get("tool_calls") or []):
                        fn = tc.get("function") or {}
                        args_val = fn.get("arguments", "")
                        if not isinstance(args_val, str):
                            args_val = json.dumps(args_val)
                        tc_map[tc.get("index", idx)] = {
                            "id": tc.get("id", f"call_{idx}"),
                            "type": tc.get("type", "function"),
                            "function": {
                                "name": fn.get("name", ""),
                                "arguments": args_val,
                            },
                        }
                else:
                    for raw_line in text.splitlines():
                        line = raw_line.strip()
                        if not line.startswith("data:"):
                            continue
                        data = line[5:].strip()
                        if data == "[DONE]":
                            break
                        try:
                            chunk = json.loads(data)
                        except json.JSONDecodeError:
                            continue
                        if chunk.get("usage"):
                            u = chunk["usage"]
                            self.last_in = u.get("prompt_tokens", self.last_in)
                            self.last_out = u.get("completion_tokens", self.last_out)
                        delta = ((chunk.get("choices") or [{}])[0]).get("delta") or {}
                        txt = delta.get("content")
                        if txt:
                            content_parts.append(txt)
                            gen_n += 1
                            if len(content_parts) == 1 and txt.lstrip().startswith(("[", "{", "`")):
                                suppress = True
                            if not suppress:
                                self.append_stream(txt)
                        for tc in delta.get("tool_calls") or []:
                            idx = tc.get("index", 0)
                            slot = tc_map.setdefault(
                                idx,
                                {"id": tc.get("id", f"call_{idx}"), "type": "function", "function": {"name": "", "arguments": ""}},
                            )
                            if tc.get("id"):
                                slot["id"] = tc["id"]
                            fn = tc.get("function") or {}
                            if fn.get("name"):
                                slot["function"]["name"] += fn["name"]
                            if fn.get("arguments"):
                                slot["function"]["arguments"] += fn["arguments"]
        except Exception as e:
            self.add("tool_err", f"LLM error: {e}")
            return {"role": "assistant", "content": ""}

        dt = max(0.01, time.monotonic() - t0)
        if gen_n:
            self.last_tok_s = gen_n / dt
            self.last_out = gen_n
        msg = {"role": "assistant", "content": "".join(content_parts)}
        if tc_map:
            msg["tool_calls"] = [tc_map[k] for k in sorted(tc_map)]
        return msg

    def run_turn(self, prompt: str) -> None:
        self.status = "THINK"
        self.add("user", prompt)
        self.messages.append({"role": "user", "content": prompt})

        last_call: tuple[str, str] | None = None
        for step in range(1, MAX_STEPS + 1):
            msg = self.call_llm()
            self.messages.append(msg)
            used_fallback = not bool(msg.get("tool_calls"))
            tool_calls = extract_tool_calls(msg)
            if not tool_calls:
                raw = (msg.get("content") or "").strip()
                if raw and raw.lstrip().startswith(("[", "{", "`")):
                    self.add("assistant", raw)
                break

            fallback_results = []
            repeated_loop = False
            for tc in tool_calls:
                fn = tc["function"]
                name = fn["name"]
                args = json.loads(fn.get("arguments") or "{}")
                sig = (name, json.dumps(args, sort_keys=True))
                if sig == last_call:
                    self.add("tool_err", f"Skipped duplicate tool call: {name}")
                    repeated_loop = True
                    break
                last_call = sig

                summary = args.get("path") or args.get("cmd") or ""
                self.status = "TOOL"
                self.add("tool_hdr", f"{name}({summary})")
                t0 = time.monotonic()
                try:
                    res = self.run_tool(name, args)
                except Exception as e:
                    res = f"ERROR: {e}"
                ms = int((time.monotonic() - t0) * 1000)
                if len(res) > MAX_TOOL_OUT:
                    res = res[:MAX_TOOL_OUT] + "\n... [truncated]"
                ok = not (res.startswith("ERROR:") or res.startswith("DENIED") or (res.startswith("exit=") and not res.startswith("exit=0")))
                self.add("tool_ok" if ok else "tool_err", f"{res[:300]}  ({ms}ms)")
                if used_fallback:
                    fallback_results.append(f"Tool result for {name}({args}):\n{res}")
                else:
                    self.messages.append({
                        "role": "tool",
                        "tool_call_id": tc.get("id", f"call_{step}"),
                        "name": name,
                        "content": res,
                    })
            if fallback_results:
                self.messages.append({"role": "user", "content": "\n\n".join(fallback_results)})
            if repeated_loop:
                self.add("sys", "Stopped repeated tool call loop")
                break

        self.status = "IDLE" 

    def handle_slash(self, cmd: str) -> bool:
        if cmd == "/exit":
            return False
        if cmd == "/clear":
            self.messages = [{"role": "system", "content": system_prompt(self.ws)}]
            self.feed = [("sys", "cleared"), ("dim", f"workspace: {self.ws}")]
            self.scroll = 0
        elif cmd == "/diff":
            if (self.ws / ".git").exists():
                r = subprocess.run(["git", "diff"], cwd=str(self.ws), capture_output=True, text=True)
                self.add("dim", r.stdout.strip() or "(no git diff)")
            else:
                self.add("dim", "\n".join(self.workspace_files(30)) or "(empty)")
        elif cmd == "/rollback":
            self.add("tool_ok", rollback_snapshot(self.ws))
        elif cmd == "/audit":
            s = Path.home() / ".local/bin/pc-audit.py"
            if s.is_file():
                r = subprocess.run([sys.executable, str(s)], capture_output=True, text=True)
                self.add("tool_ok", (r.stdout or r.stderr).strip())
            else:
                self.add("tool_err", f"missing {s}")
        else:
            self.add("tool_err", f"unknown command: {cmd}")
        return True

    def loop(self) -> None:
        curses.curs_set(1)
        self.scr.keypad(True)
        self.scr.timeout(100)
        self.draw()
        while True:
            try:
                ch = self.scr.get_wch()
            except curses.error:
                self.draw()
                continue
            except (KeyboardInterrupt, EOFError):
                break
            if self.status == "CONFIRM":
                if ch in ("y", "Y"):
                    self._approve_ans = True
                    self._approve_evt.set()
                elif ch in ("n", "N", "\x1b", "\n", "\r", curses.KEY_ENTER):
                    self._approve_ans = False
                    self._approve_evt.set()
                self.draw()
                continue
            if ch in ("\n", "\r", curses.KEY_ENTER):
                text = self.buf.strip()
                self.buf = ""
                if not text:
                    self.draw()
                    continue
                if text.startswith("/"):
                    if not self.handle_slash(text):
                        break
                    self.draw()
                    continue
                if self.status != "IDLE":
                    self.add("tool_err", "busy — wait for current task")
                else:
                    self.worker = threading.Thread(target=self.run_turn, args=(text,), daemon=True)
                    self.worker.start()
            elif ch in ("\x02", curses.KEY_F2):
                self.show_sidebar = not self.show_sidebar
                self.draw()
            elif ch == "\x0c":
                self.scroll = 0
                self.draw()
            elif ch == "\x03":
                break
            elif ch == curses.KEY_PPAGE:
                self.scroll += 8
                self.draw()
            elif ch == curses.KEY_NPAGE:
                self.scroll = max(0, self.scroll - 8)
                self.draw()
            elif ch in (curses.KEY_BACKSPACE, "\x7f", "\b"):
                self.buf = self.buf[:-1]
                self.draw()
            elif isinstance(ch, str) and ch.isprintable():
                self.buf += ch
                self.draw()


def main() -> None:
    if len(sys.argv) < 2:
        print("usage: tools/tui.py <workspace_dir>", file=sys.stderr)
        sys.exit(2)
    ws = Path(sys.argv[1]).expanduser().resolve()
    ws.mkdir(parents=True, exist_ok=True)
    curses.wrapper(lambda stdscr: App(stdscr, ws).loop())


if __name__ == "__main__":
    main()
