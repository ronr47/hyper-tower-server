#!/usr/bin/env python3
"""
tools/agent.py — Local-first sovereign coding agent REPL.
Target: llama-server (OpenAI-compatible SSE endpoint) on localhost:9931.
Features:
  - SSE streaming with raw JSON/fence suppression
  - Native tool_calls + JSON fallback + fenced python/bash fallback executor
  - Workspace-scoped write_file / read_file / list_dir / run_shell
  - Interactive y/N approval gate on run_shell
  - Atomic specsh rollback on non-zero shell exit (if specsh present)
  - 12-turn rolling context window + 4000-char tool output truncation
  - REPL commands: /diff, /rollback, /clear, /exit
"""
import json
import os
import re
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ui

API_BASE = os.environ.get("AGENT_API_BASE", "http://127.0.0.1:9931")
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
        "1. ACT WITH TOOLS, NOT TUTORIALS: When asked to create, edit, or install something, "
        "use write_file and run_shell directly. Do not print generic how-to guides.\n"
        "2. ALWAYS TEST AFTER WRITING: After calling write_file, immediately call run_shell to "
        "run/verify the code (e.g. python3 <file> or relevant test). Never claim code works without executing it.\n"
        "3. LOCAL-ONLY, ZERO-SAAS: Prefer zero-dependency local Linux tools (Python stdlib, bash, cron, "
        "systemd --user timers). Never suggest cloud SaaS (SendGrid, AWS, Heroku, MongoDB Atlas, etc.), "
        "heavy frameworks, or fake placeholder repos (e.g. github.com/yourusername/...).\n"
        "4. WORKSPACE-SCOPED: Inspect before editing. Stay concise and exact."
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
    subprocess.run(
        [SPECSH_BIN, "--snapshot", str(ws), str(SNAPSHOT_PATH)],
        capture_output=True,
        text=True,
    )


def rollback_snapshot(ws: Path) -> str:
    if not SPECSH_BIN or not SNAPSHOT_PATH.exists():
        return "[rollback] unavailable (specsh or snapshot missing)"
    r = subprocess.run(
        [SPECSH_BIN, "--restore", str(SNAPSHOT_PATH), str(ws)],
        capture_output=True,
        text=True,
    )
    if r.returncode == 0:
        return f"[rollback] rolled back {ws} from {SNAPSHOT_PATH}"
    return f"[rollback] failed: {(r.stderr or r.stdout).strip()}"


def run_tool(ws: Path, name: str, args: dict) -> str:
    if name == "write_file":
        take_snapshot(ws)
        p = resolve_safe(ws, args["path"])
        p.parent.mkdir(parents=True, exist_ok=True)
        content = args["content"]
        p.write_text(content, encoding="utf-8")
        return f"wrote {len(content.encode('utf-8'))} bytes to {args['path']}"

    if name == "read_file":
        p = resolve_safe(ws, args["path"])
        if not p.is_file():
            return f"ERROR: file not found: {args['path']}"
        return p.read_text(encoding="utf-8", errors="replace")

    if name == "list_dir":
        p = resolve_safe(ws, args.get("path") or ".")
        if not p.is_dir():
            return f"ERROR: directory not found: {args.get('path')}"
        entries = sorted(e.name + ("/" if e.is_dir() else "") for e in p.iterdir())
        return "\n".join(entries) if entries else "(empty)"

    if name == "run_shell":
        cmd = args["cmd"]
        if not ui.approve_prompt(cmd):
            return "DENIED by user"
        take_snapshot(ws)
        r = subprocess.run(
            ["bash", "-lc", cmd],
            cwd=str(ws),
            capture_output=True,
            text=True,
            timeout=120,
        )
        out = ((r.stdout or "") + (r.stderr or "")).strip()
        if r.returncode != 0:
            rb = rollback_snapshot(ws)
            return f"exit={r.returncode}\n{rb}\n{out}".strip()
        return f"exit=0\n{out}".strip()

    raise ValueError(f"unknown tool: {name}")


def trim_messages(messages: list) -> list:
    if len(messages) <= MAX_HISTORY + 1:
        return messages
    return [messages[0]] + messages[-MAX_HISTORY:]


def call_llm(messages: list) -> dict:
    payload = {
        "messages": trim_messages(messages),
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
    content_parts = []
    tc_map = {}
    printing = False
    with ui.StatusSpinner("thinking…", os.environ.get("AGENT_MODEL_LABEL", "qwen2.5-coder-16k"), ui.git_branch(os.getcwd())):
        resp_ctx = urllib.request.urlopen(req, timeout=120)
    with resp_ctx as resp:
        for raw in resp:
            line = raw.decode("utf-8", errors="replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                break
            try:
                chunk = json.loads(data)
            except json.JSONDecodeError:
                continue
            delta = (chunk.get("choices") or [{}])[0].get("delta") or {}
            txt = delta.get("content")
            if txt:
                content_parts.append(txt)
                if not printing and content_parts[0].lstrip().startswith(("[", "{", "`")):
                    pass
                else:
                    printing = True
                    print(txt, end="", flush=True)
            for tc in delta.get("tool_calls") or []:
                idx = tc.get("index", 0)
                slot = tc_map.setdefault(
                    idx,
                    {
                        "id": tc.get("id", f"call_{idx}"),
                        "type": "function",
                        "function": {"name": "", "arguments": ""},
                    },
                )
                if tc.get("id"):
                    slot["id"] = tc["id"]
                fn = tc.get("function") or {}
                if fn.get("name"):
                    slot["function"]["name"] += fn["name"]
                if fn.get("arguments"):
                    slot["function"]["arguments"] += fn["arguments"]
    if printing:
        print()
    msg = {"role": "assistant", "content": "".join(content_parts)}
    if tc_map:
        msg["tool_calls"] = [tc_map[k] for k in sorted(tc_map)]
    return msg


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
        if "name" in item and "arguments" in item:
            args = item["arguments"]
            if not isinstance(args, str):
                args = json.dumps(args)
            out.append({
                "id": f"fallback_{i}",
                "type": "function",
                "function": {"name": item["name"], "arguments": args},
            })
    return out


def show_diff(ws: Path) -> None:
    if (ws / ".git").exists():
        r = subprocess.run(["git", "diff"], cwd=str(ws), capture_output=True, text=True)
        print(r.stdout.strip() or "(no git diff)")
    else:
        files = sorted(str(p.relative_to(ws)) for p in ws.rglob("*") if p.is_file())
        print("Workspace files (non-git):")
        for f in files:
            print(f"  {f}")


def run_turn(ws: Path, messages: list, seen_calls: dict) -> None:
    for step in range(1, MAX_STEPS + 1):
        msg = call_llm(messages)
        messages.append(msg)

        used_fallback = not bool(msg.get("tool_calls"))
        tool_calls = extract_tool_calls(msg)
        if not tool_calls:
            raw = (msg.get("content") or "").strip()
            if raw and raw.lstrip().startswith(("[", "{", "`")):
                print(raw)
            return

        fallback_results = []
        for tc in tool_calls:
            fn = tc["function"]
            name = fn["name"]
            args = json.loads(fn.get("arguments") or "{}")
            key = (name, json.dumps(args, sort_keys=True))
            prev = seen_calls.get(key)
            if isinstance(prev, tuple):
                prev_out, prev_count = prev
                if prev_out.startswith("exit=0"):
                    print(f"[{step}] SKIP duplicate {name}({args}) — already succeeded", file=sys.stderr)
                    print(f"Completed. Last output:\n{prev_out}")
                    return
                if prev_count >= 2:
                    print(f"[{step}] STOP repeated {name}({args}) after {prev_count} attempts", file=sys.stderr)
                    return
            summary = args.get("path") or args.get("cmd") or ""
            t0 = time.monotonic()
            try:
                result = run_tool(ws, name, args)
            except Exception as e:
                result = f"ERROR: {e}"
            elapsed_ms = int((time.monotonic() - t0) * 1000)
            if len(result) > MAX_TOOL_OUT:
                result = result[:MAX_TOOL_OUT] + f"\n... [truncated {len(result) - MAX_TOOL_OUT} chars]"
            prev_count = seen_calls[key][1] if isinstance(seen_calls.get(key), tuple) else 0
            seen_calls[key] = (result, prev_count + 1)
            ok = not (result.startswith("ERROR:") or result.startswith("DENIED") or (result.startswith("exit=") and not result.startswith("exit=0")))
            ui.render_tool_panel(name, str(summary), f"{result}\n({elapsed_ms}ms)", ok)
            if used_fallback:
                fallback_results.append(f"Tool result for {name}({args}):\n{result}")
            else:
                messages.append({
                    "role": "tool",
                    "tool_call_id": tc.get("id", f"call_{step}"),
                    "name": name,
                    "content": result,
                })
        if fallback_results:
            messages.append({"role": "user", "content": "\n\n".join(fallback_results)})


def main() -> None:
    args = sys.argv[1:]
    if not args:
        print("usage: agent.py <workspace_dir> [prompt]", file=sys.stderr)
        sys.exit(2)

    ws = Path(args[0]).expanduser().resolve()
    ws.mkdir(parents=True, exist_ok=True)
    messages = [{"role": "system", "content": system_prompt(ws)}]
    seen_calls: dict = {}

    if len(args) > 1:
        prompt = " ".join(args[1:])
        messages.append({"role": "user", "content": prompt})
        run_turn(ws, messages, seen_calls)
        return

    ui.render_header(os.environ.get("AGENT_MODEL_LABEL", "qwen2.5-coder-16k"), str(ws))
    turn = 1
    while True:
        try:
            line = ui.read_input(os.environ.get("AGENT_MODEL_LABEL", "qwen2.5-coder-16k"), f"{len(messages)-1}", str(MAX_HISTORY), "$0.000", ui.git_branch(str(ws)), 0.0)
        except (EOFError, KeyboardInterrupt):
            print()
            break
        if not line:
            continue
        if line == "/exit":
            break
        if line == "/clear":
            messages = [{"role": "system", "content": system_prompt(ws)}]
            seen_calls.clear()
            turn = 1
            print(ui.C.dim("[cleared]"))
            continue
        if line == "/audit":
            audit_script = Path.home() / ".local/bin/pc-audit.py"
            if audit_script.is_file():
                r = subprocess.run([sys.executable, str(audit_script)], capture_output=True, text=True)
                print((r.stdout or r.stderr).strip())
            else:
                print(ui.C.warn(f"missing: {audit_script}"))
            continue
        if line == "/diff":
            show_diff(ws)
            continue
        if line == "/rollback":
            print(rollback_snapshot(ws))
            continue
        messages.append({"role": "user", "content": line})
        run_turn(ws, messages, seen_calls)
        turn += 1


if __name__ == "__main__":
    main()
