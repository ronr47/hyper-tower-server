#!/usr/bin/env python3
"""Minimal sovereign coding agent loop: llama-server (9931) + specsh --snapshot."""

import json
import subprocess
import sys
import urllib.request
from pathlib import Path

LLAMA_URL = "http://127.0.0.1:9931/v1/chat/completions"
SPECSH_BIN = Path.home() / "MONOLITHIC_APPLIANCE/apex_null/specsh/target/release/specsh"
SNAPSHOT_IMG = Path("/tmp/agent_last_good.ll")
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
    res = subprocess.run(
        [str(SPECSH_BIN), "--snapshot", str(SNAPSHOT_IMG), str(ws)],
        capture_output=True,
        text=True,
        timeout=15,
    )
    return (res.stdout + res.stderr).strip()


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
        snapshot(ws)  # fail-closed checkpoint before shell exec
        res = subprocess.run(
            ["bash", "-lc", args["cmd"]],
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=30,
        )
        out = (res.stdout + res.stderr).strip()
        return f"exit={res.returncode}\n{out[:4000]}"

    return f"unknown tool: {name}"


def call_llm(messages: list) -> dict:
    payload = json.dumps(
        {
            "messages": messages,
            "tools": TOOLS,
            "tool_choice": "auto",
            "temperature": 0.1,
        }
    ).encode()
    req = urllib.request.Request(
        LLAMA_URL,
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        return json.loads(resp.read())["choices"][0]["message"]


import re

def extract_tool_calls(msg: dict) -> list:
    if msg.get("tool_calls"):
        return msg["tool_calls"]
    content = (msg.get("content") or "").strip()
    m = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", content, re.S)
    raw = m.group(1) if m else (content if content.startswith("{") else "")
    if not raw:
        return []
    try:
        obj = json.loads(raw)
        if "name" in obj and "arguments" in obj:
            return [{"id": "fallback_1", "function": {"name": obj["name"], "arguments": json.dumps(obj["arguments"])}}]
    except json.JSONDecodeError:
        pass
    return []

def main() -> None:
    if len(sys.argv) < 3:
        print("usage: agent.py <workspace_dir> <prompt>", file=sys.stderr)
        sys.exit(1)

    ws = Path(sys.argv[1]).resolve()
    prompt = " ".join(sys.argv[2:])
    messages = [
        {"role": "system", "content": f"You are a concise coding agent. Workspace: {ws}. Use tools carefully."},
        {"role": "user", "content": prompt},
    ]

    for step in range(1, MAX_STEPS + 1):
        msg = call_llm(messages)
        messages.append(msg)

        tool_calls = extract_tool_calls(msg)
        if not tool_calls:
            print(msg.get("content", ""))
            return

        for tc in tool_calls:
            fn = tc["function"]
            name = fn["name"]
            args = json.loads(fn.get("arguments") or "{}")
            print(f"[{step}] {name}({args})", file=sys.stderr)
            try:
                result = run_tool(ws, name, args)
            except Exception as e:
                result = f"ERROR: {e}"
            messages.append(
                {
                    "role": "tool",
                    "tool_call_id": tc.get("id", f"call_{step}"),
                    "name": name,
                    "content": result,
                }
            )

    print("stopped: reached MAX_STEPS", file=sys.stderr)


if __name__ == "__main__":
    main()
