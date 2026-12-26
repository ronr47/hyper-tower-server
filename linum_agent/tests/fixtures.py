"""UNIT-TEST FIXTURES ONLY. Nothing here can satisfy live acceptance.

FakeLLM: a scripted loopback server speaking the llama-server endpoints used by the engine
(/v1/models, /props, /slots, /v1/chat/completions). FAKE_SPECSH: a stand-in executable that
mimics the specsh --exec/--commit/--discard report contract using a plain directory copy
(no namespaces), delegating --snapshot/--restore to the real specsh when present.
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Callable, Dict, List, Optional

Responder = Callable[[str, str], str]  # (agent id from system prompt, user prompt) -> content


class FakeLLM:
    def __init__(self, responder: Responder, model: str = "fixture-model", n_ctx: int = 16384,
                 slots: int = 1, returned_model: Optional[str] = None) -> None:
        self.responder, self.model, self.n_ctx, self.slots = responder, model, n_ctx, slots
        self.returned_model = returned_model or model
        self.calls: List[Dict[str, str]] = []
        self.max_tokens_seen: List[Optional[int]] = []
        self.stream_delay = 0.0         # seconds between SSE chunks (deadline / cancel tests)
        self.truncate_stream = False    # omit [DONE]
        self.redirect_to: Optional[str] = None
        self.prompt_tokens: Optional[int] = None  # override /tokenize count (budget tests)
        self.active = 0
        self.max_active = 0
        self._lock = threading.Lock()
        fake = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a: object) -> None:
                pass

            def _send(self, obj: object, code: int = 200) -> None:
                body = json.dumps(obj).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self) -> None:
                if self.path == "/v1/models":
                    self._send({"data": [{"id": fake.model}]})
                elif self.path == "/props":
                    self._send({"total_slots": fake.slots, "default_generation_settings": {"n_ctx": fake.n_ctx}})
                elif self.path == "/slots":
                    self._send([{"id": 0, "n_ctx": fake.n_ctx}])
                else:
                    self._send({"error": "not found"}, 404)

            def _sse(self, content: str, model: str) -> None:
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                chunks = [{"choices": [{"index": 0, "delta": {"role": "assistant", "content": None},
                                        "finish_reason": None}]}]
                step = max(1, len(content) // 4)
                chunks += [{"choices": [{"index": 0, "delta": {"content": content[i:i + step]}, "finish_reason": None}]}
                           for i in range(0, len(content), step)]
                chunks.append({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})
                chunks.append({"choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 5},
                               "timings": {"predicted_per_second": 50.0}})
                try:
                    for c in chunks:
                        if fake.stream_delay:
                            time.sleep(fake.stream_delay)
                        self.wfile.write(f"data: {json.dumps({**c, 'model': model})}\n\n".encode())
                        self.wfile.flush()
                    if not fake.truncate_stream:
                        self.wfile.write(b"data: [DONE]\n\n")
                except (BrokenPipeError, ConnectionResetError):
                    pass  # the client hung up (cancel/deadline tests): expected

            def do_POST(self) -> None:
                req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path == "/apply-template":
                    text = "".join(f"<{m['role']}>{m['content']}" for m in req["messages"])
                    return self._send({"prompt": text})
                if self.path == "/tokenize":
                    n = fake.prompt_tokens if fake.prompt_tokens is not None else len(req["content"]) // 4
                    return self._send({"tokens": list(range(n))})
                if fake.redirect_to:
                    self.send_response(302)
                    self.send_header("Location", fake.redirect_to)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                system = req["messages"][0]["content"]
                agent = system.split(":", 1)[0].replace("You are ", "").strip()
                user = req["messages"][-1]["content"]
                with fake._lock:
                    fake.active += 1
                    fake.max_active = max(fake.max_active, fake.active)
                    fake.calls.append({"agent": agent, "system": system, "user": user})
                try:
                    content = fake.responder(agent, user)
                finally:
                    with fake._lock:
                        fake.active -= 1
                fake.max_tokens_seen.append(req.get("max_tokens"))
                if req.get("stream"):
                    return self._sse(content, fake.returned_model)
                self._send({"model": fake.returned_model, "choices": [{"message": {"content": content}}],
                            "usage": {"prompt_tokens": 10, "completion_tokens": 5},
                            "timings": {"predicted_per_second": 50.0}})
                return None

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.endpoint = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


FAKE_SPECSH = r'''#!/usr/bin/env -S python3 -I
import json, os, shutil, subprocess, sys
from pathlib import Path
BASE = Path(os.environ["FAKE_SPECSH_BASE"])
REAL = os.environ.get("REAL_SPECSH", "")
def rep(mode, b, ok, code, sb, detail):
    sys.stderr.write("SPECSH_REPORT " + json.dumps({"mode": mode, "branch": b, "ok": ok, "exit_code": code,
                     "sandbox_ok": sb, "detail": detail}) + "\n")
    sys.exit(0 if ok else (code or 1))
a = sys.argv[1:]
if a and a[0] in ("--snapshot", "--restore"):
    os.execv(REAL, [REAL, *a])
if a == ["--exec"]:
    sys.stderr.write("usage: specsh --exec <branch_id> <target_dir> <cmd>\n"); sys.exit(2)
if a and a[0] == "--exec" and len(a) == 4:
    b, target, cmd = a[1], Path(a[2]), a[3]
    if os.environ.get("FAKE_SANDBOX_BLOCKED") == "1":
        sys.stderr.write("specsh sandbox: write /proc/self/uid_map: Operation not permitted\n")
        rep("exec", b, False, 112, False, "sandbox setup failed")
    root = BASE / b
    shutil.rmtree(root, ignore_errors=True)
    merged, upper = root / "merged", root / "upper"
    shutil.copytree(target, merged, ignore=shutil.ignore_patterns(".git"))
    p = subprocess.run(["bash", "-c", cmd], cwd=merged, capture_output=True, text=True)
    if os.environ.get("FAKE_EXEC_EXTRA") == "1":
        (merged / "unexpected.txt").write_text("x")
    sys.stdout.write(p.stdout); sys.stderr.write(p.stderr)
    for f in merged.rglob("*"):
        if f.is_file():
            rel = f.relative_to(merged); orig = target / rel
            if not orig.is_file() or orig.read_bytes() != f.read_bytes():
                (upper / rel).parent.mkdir(parents=True, exist_ok=True); shutil.copy2(f, upper / rel)
    upper.mkdir(parents=True, exist_ok=True)
    rep("exec", b, p.returncode == 0, p.returncode, True, str(upper))
if a and a[0] == "--commit" and len(a) == 3:
    b, target = a[1], Path(a[2]); upper = BASE / b / "upper"
    if not upper.is_dir():
        rep("commit", b, False, 1, True, "no such branch")
    for f in upper.rglob("*"):
        if f.is_file():
            dst = target / f.relative_to(upper); dst.parent.mkdir(parents=True, exist_ok=True); shutil.copy2(f, dst)
            if os.environ.get("FAKE_COMMIT_CORRUPT") == "1":
                dst.write_text(dst.read_text() + "#corrupted-by-fault-injection\n")
    shutil.rmtree(BASE / b); rep("commit", b, True, 0, True, "committed and discarded")
if a and a[0] == "--discard" and len(a) == 2:
    shutil.rmtree(BASE / a[1], ignore_errors=True); rep("discard", a[1], True, 0, True, "discarded")
sys.stderr.write("fake specsh: bad args\n"); sys.exit(2)
'''


def write_fake_specsh(directory: Path) -> Path:
    path = directory / "fake-specsh"
    path.write_text(FAKE_SPECSH, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def make_repo(root: Path, files: Dict[str, str]) -> Path:
    for rel, content in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
    return root


def clean_env() -> Dict[str, str]:
    """Environment the VXNQR egress check accepts: no proxies, loopback exempt."""
    env = {k: v for k, v in os.environ.items() if "proxy" not in k.lower()}
    env.update({"NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"})
    return env


def tmpdir() -> Path:
    return Path(tempfile.mkdtemp(prefix="linum-agent-test-"))


def rmtree(p: Path) -> None:
    shutil.rmtree(p, ignore_errors=True)
