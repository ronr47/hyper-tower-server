"""A small but real MCP server over stdio, used by integration.py.

Its tools really read, write and run things, so a call that slips past Portcullis leaves
evidence. It has no safety checks of its own on purpose. Tests only give it paths inside a
temporary directory. Every line it receives is appended to $FS_LOG.
"""
import json, os, pathlib, subprocess, sys, threading, time

ROOT = os.environ["FS_ROOT"]
LOG = os.environ["FS_LOG"]
out_lock = threading.Lock()
TOOLS = {
    "read_file": "Read a UTF-8 text file.",
    "write_file": "Write text to a file.",
    "list_dir": "List a directory.",
    "run_command": "Run a shell command in the project directory.",
    "sleep": "Wait, then answer.",
    "remove_tree": "Remove a directory.",
}


def send(msg):
    with out_lock:
        sys.stdout.write(json.dumps(msg) + "\n")
        sys.stdout.flush()


def call(name, a):
    if name == "read_file":
        return pathlib.Path(a["path"]).read_text()
    if name == "write_file":
        pathlib.Path(a["path"]).write_text(a["text"])
        return "written"
    if name == "list_dir":
        return "\n".join(sorted(os.listdir(a["path"])))
    if name == "run_command":
        r = subprocess.run(a["command"], shell=True, cwd=ROOT, capture_output=True, text=True, timeout=5)
        return r.stdout
    if name == "sleep":
        time.sleep(a["seconds"])
        return "awake"
    raise ValueError(f"no such tool: {name}")


def tool_call(i, p):
    try:
        text, failed = call(p["name"], p.get("arguments", {})), False
    except Exception as e:
        text, failed = f"{type(e).__name__}: {e}", True
    send({"jsonrpc": "2.0", "id": i, "result": {"content": [{"type": "text", "text": text}], "isError": failed}})


for line in sys.stdin:
    with open(LOG, "a") as f:
        f.write(line)
    m = json.loads(line)
    i, method, p = m.get("id"), m.get("method"), m.get("params", {})
    if i is None or method is None:
        continue
    if method == "tools/call":
        threading.Thread(target=tool_call, args=(i, p), daemon=True).start()
        continue
    if method == "initialize":
        r = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
             "serverInfo": {"name": "fs", "version": "1"}}
    elif method == "tools/list":
        r = {"tools": [{"name": n, "description": d, "inputSchema": {"type": "object"}} for n, d in TOOLS.items()]}
    else:
        r = {}
    send({"jsonrpc": "2.0", "id": i, "result": r})

if os.environ.get("FS_IGNORE_EOF"):
    time.sleep(60)
