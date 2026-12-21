#!/usr/bin/env python3
"""Minimal sovereign coding agent loop: llama-server (9931) + specsh --snapshot."""

import json
import re
import subprocess
import sys
import urllib.request
import urllib.error
from pathlib import Path

LLAMA_URL = "http://127.0.0.1:9931/v1/chat/completions"
SPECSH_BIN = Path.home() / "MONOLITHIC_APPLIANCE/apex_null/specsh/target/release/specsh"
SNAPSHOT_IMG = Path("/tmp/agent_last_good.ll")
API_BASE = "http://localhost:9931"
MAX_TOOL_OUT = 4000
MAX_HISTORY = 12
MAX_STEPS = 12

TOOLS = [
    {
        "type": "function",
        "function": {
            "name": "read_file",
            "description": "Read a UTF-8 text file inside the workspace.",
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
            "name": "write_file",
            "description": "Write content to a file inside the workspace (snapshots first).",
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
            "name": "run_shell",
            "description": "Run a bash command in the workspace (snapshots first).",
            "parameters": {
                "type": "object",
                "properties": {"cmd": {"type": "string"}},
                "required": ["cmd"],
            },
        },
    },
]


def safe_path(ws: Path, rel: str) -> Path:
    target = (ws / rel).resolve()
    if not str(target).startswith(str(ws.resolve())):
        raise ValueError(f"path escapes workspace: {rel}")
    return target


def snapshot(ws: Path) -> str:
    try:
        res = subprocess.run(
            [str(SPECSH_BIN), "--snapshot", str(SNAPSHOT_IMG), str(ws)],
            capture_output=True,
            text=True,
            timeout=60,
        )
        return (res.stdout + res.stderr).strip()
    except subprocess.TimeoutExpired:
        return "snapshot skipped: timed out after 60s"


def confirm_shell(cmd: str) -> bool:
    if "--auto-approve" in sys.argv:
        return True
    try:
        ans = input(f"  [approve run_shell] {cmd} [y/N]: ").strip().lower()
    except EOFError:
        return False
    return ans in ("y", "yes")


def restore_snapshot(ws: Path) -> str:
    if not SNAPSHOT_IMG.exists():
        return "rollback skipped: no snapshot image"
    # Try specsh --restore <img_path> <ws_path> if wired
    res = subprocess.run(
        [str(SPECSH_BIN), "--restore", str(SNAPSHOT_IMG), str(ws)],
        capture_output=True,
        text=True,
        timeout=15,
    )
    if res.returncode == 0:
        return f"rolled back {ws} from {SNAPSHOT_IMG}"
    return (
        f"snapshot saved at {SNAPSHOT_IMG} "
        f"(auto-restore exit={res.returncode}: {(res.stderr or res.stdout).strip()[:200]})"
    )


def run_tool(ws: Path, name: str, args: dict) -> str:
    if name == "read_file":
        p = safe_path(ws, args["path"])
        return p.read_text()[:8000]

    if name == "write_file":
        snapshot(ws)  # fail-closed checkpoint before mutation
        p = safe_path(ws, args["path"])
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(args["content"])
        return f"wrote {len(args['content'])} bytes to {args['path']}"

    if name == "run_shell":
        cmd = args["cmd"]
        if not confirm_shell(cmd):
            return "DENIED by user before execution"
        snapshot(ws)  # fail-closed checkpoint before shell exec
        res = subprocess.run(
            ["bash", "-c", cmd],
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=30,
        )
        out = (res.stdout + res.stderr).strip()
        if res.returncode != 0:
            rb = restore_snapshot(ws)
            return f"exit={res.returncode}\n[rollback] {rb}\n{out[:4000]}"
        return f"exit={res.returncode}\n{out[:4000]}"

    return f"unknown tool: {name}"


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
        data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json"},
    )
    content_parts = []
    tc_map = {}
    printing = False
    try:
        resp_ctx = urllib.request.urlopen(req, timeout=120)
    except (TimeoutError, urllib.error.URLError, OSError) as e:
        print(f"\n[LLM request failed: {e}]", flush=True)
        return {"role": "assistant", "content": ""}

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
                # Stream plain text live; suppress raw JSON tool-call arrays until parsed
                if not printing and content_parts[0].lstrip().startswith(("[", "{", "`")):
                    pass
                else:
                    printing = True
                    print(txt, end="", flush=True)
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
        # Fallback: extract fenced python/bash blocks when the 7B model outputs prose
        derived = []
        for idx, blk in enumerate(re.finditer(r"```(python|py|bash|sh)\s*\n(.*?)```", content, re.S)):
            lang, body = blk.group(1), blk.group(2).strip()
            if not body:
                continue
            lines = body.splitlines()
            first = lines[0].strip()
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
        if derived:
            return derived
        return []
    try:
        data = json.loads(raw)
    except json.JSONDecodeError:
        return []
    items = data if isinstance(data, list) else [data]
    out = []
    for i, obj in enumerate(items, 1):
        if isinstance(obj, dict) and "name" in obj and "arguments" in obj:
            out.append({
                "id": f"fallback_{i}",
                "function": {"name": obj["name"], "arguments": json.dumps(obj["arguments"])},
            })
    return out

HISTORY_FILE = ".agent_history.json"


def load_history(ws: Path) -> list:
    hf = ws / HISTORY_FILE
    if hf.exists():
        try:
            data = json.loads(hf.read_text())
            if isinstance(data, list) and data:
                return data
        except (json.JSONDecodeError, OSError):
            pass
    return [
        {"role": "system", "content": (
            f"You are a local-first sovereign coding agent. Workspace: {ws}.\n"
            "RULES:\n"
            "1. ACT WITH TOOLS, NOT TUTORIALS: When asked to create, edit, or install something, use write_file and run_shell directly. Do not print generic how-to guides.\n"
            "2. ALWAYS TEST AFTER WRITING: After calling write_file, immediately call run_shell to run/verify the code (e.g. python3 <file> or relevant test). Never claim code works without executing it.\n"
            "3. LOCAL-ONLY, ZERO-SAAS: Prefer zero-dependency local Linux tools (Python stdlib, bash, cron, systemd --user timers). Never suggest cloud SaaS (SendGrid, AWS, Heroku, MongoDB Atlas, etc.), heavy frameworks, or fake placeholder repos (e.g. github.com/yourusername/...).\n"
            "4. WORKSPACE-SCOPED: Inspect before editing. Stay concise and exact."
        )}
    ]


def save_history(ws: Path, messages: list) -> None:
    try:
        (ws / HISTORY_FILE).write_text(json.dumps(messages, indent=2))
    except OSError:
        pass


def cmd_diff(ws: Path) -> None:
    res = subprocess.run(
        ["git", "status", "-s"],
        cwd=ws,
        capture_output=True,
        text=True,
    )
    if res.returncode == 0:
        diff = subprocess.run(["git", "diff"], cwd=ws, capture_output=True, text=True)
        out = (res.stdout + "\n" + diff.stdout).strip()
        print(out or "(clean git workspace)")
    else:
        files = sorted(str(f.relative_to(ws)) for f in ws.rglob("*") if f.is_file() and f.name != HISTORY_FILE)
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
            return

        fallback_results = []
        for tc in tool_calls:
            fn = tc["function"]
            name = fn["name"]
            args = json.loads(fn.get("arguments") or "{}")
            key = (name, json.dumps(args, sort_keys=True))
            if key in seen_calls and seen_calls[key].startswith("exit=0"):
                print(f"[{step}] SKIP duplicate {name}({args}) — already succeeded", file=sys.stderr)
                print(f"Completed. Last output:\n{seen_calls[key]}")
                return
            print(f"[{step}] {name}({args})", file=sys.stderr)
            try:
                result = run_tool(ws, name, args)
            except Exception as e:
                result = f"ERROR: {e}"
            if len(result) > MAX_TOOL_OUT:
                result = result[:MAX_TOOL_OUT] + f"\n... [truncated {len(result) - MAX_TOOL_OUT} chars]"
            seen_calls[key] = result
            print(f"    -> {result[:200].replace(chr(10), ' | ')}", file=sys.stderr)
            if used_fallback:
                fallback_results.append(f"Tool result for {name}({args}):\n{result}")
            else:
                messages.append(
                    {
                        "role": "tool",
                        "tool_call_id": tc.get("id", f"call_{step}"),
                        "name": name,
                        "content": result,
                    }
                )
        if fallback_results:
            fallback_results.append(
                "If the user's request is now satisfied, respond with a concise final answer and NO tool calls."
            )
            messages.append({"role": "user", "content": "\n\n".join(fallback_results)})

    print("stopped: reached MAX_STEPS", file=sys.stderr)

def main() -> None:
    args = [a for a in sys.argv[1:] if a != "--auto-approve"]
    if len(args) < 1:
        print("usage: agent.py <workspace_dir> [prompt]", file=sys.stderr)
        sys.exit(1)

    ws = Path(args[0]).resolve()
    ws.mkdir(parents=True, exist_ok=True)
    messages = load_history(ws)
    seen_calls = {}

    if len(args) >= 2:
        prompt = " ".join(args[1:])
        messages.append({"role": "user", "content": prompt})
        run_turn(ws, messages, seen_calls)
        save_history(ws, messages)
        return

    print(f"sovereign agent REPL | workspace: {ws}")
    print("commands: /diff  /rollback  /clear  /exit")
    while True:
        try:
            line = input("\nagent> ").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            break
        if not line:
            continue
        if line in ("/exit", "/quit"):
            break
        if line == "/diff":
            cmd_diff(ws)
            continue
        if line == "/rollback":
            print(restore_snapshot(ws))
            continue
        if line == "/clear":
            hf = ws / HISTORY_FILE
            if hf.exists():
                hf.unlink()
            messages = load_history(ws)
            seen_calls.clear()
            print("history cleared.")
            continue

        seen_calls.clear()
        messages.append({"role": "user", "content": line})
        run_turn(ws, messages, seen_calls)
        save_history(ws, messages)


if __name__ == "__main__":
    main()
