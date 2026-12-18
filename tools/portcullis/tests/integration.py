"""Integration tests against a real filesystem and shell MCP server (fs_server.py).
Run: cargo build --release && python3 tests/integration.py
Everything happens in a temporary directory. A blocked call is checked twice: the client sees
the refusal, and the server never received the call."""
import json, os, pathlib, queue, subprocess, sys, tempfile, threading, time, unittest

HERE = pathlib.Path(__file__).resolve().parent
BIN = os.environ.get("PORTCULLIS_BIN", str(HERE.parent / "target/release/portcullis"))
AWS = "AK" + "IAABCDEFGHIJ234567"  # fake, assembled so secret scanners ignore this file

POLICY = """
[[rule]]
tool = "read_file"
action = "allow"
only_args = ["path"]
  [[rule.check]]
  arg = "path"
  within = ["{root}"]
  forbids = '(^|/)(\\.env|\\.ssh|id_[a-z0-9]+)(/|$)'
[[rule]]
tool = "write_file"
action = "allow"
  [[rule.check]]
  arg = "path"
  within = ["{root}"]
[[rule]]
tool = "list_dir"
action = "allow"
  [[rule.check]]
  arg = "path"
  within = ["{root}"]
[[rule]]
tool = "run_command"
action = "allow"
  [[rule.check]]
  arg = "command"
  matches = 'echo [a-z ]+|ls'
[[rule]]
tool = "sleep"
action = "allow"
"""


class Client:
    def __init__(self, t, policy=None, **env):
        if policy is not None:
            t.policy.write_text(policy)
        self.err = tempfile.TemporaryFile()
        self.p = subprocess.Popen(
            [BIN, "run", "--policy", str(t.policy), "--name", "fs", "--session", "s", "--",
             sys.executable, str(HERE / "fs_server.py")],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err,
            env={**os.environ, "PORTCULLIS_STATE": str(t.state), "FS_ROOT": str(t.root), "FS_LOG": str(t.log), **env})
        self.q, self.n = queue.Queue(), 0
        self.reader = threading.Thread(target=self._pump, daemon=True)
        self.reader.start()
        t.addCleanup(self._stop)

    def _pump(self):
        for line in self.p.stdout:
            self.q.put(line)
        self.q.put(None)

    def _stop(self):
        if self.p.poll() is None:
            self.p.kill()
        self.p.wait()
        try:
            self.p.stdin.close()
        except BrokenPipeError:
            pass
        self.reader.join(timeout=10)
        self.p.stdout.close()
        self.err.close()

    def raw(self, data):
        self.p.stdin.write((data if isinstance(data, bytes) else data.encode()) + b"\n")
        self.p.stdin.flush()

    def get(self, timeout=10):
        line = self.q.get(timeout=timeout)
        return None if line is None else json.loads(line)

    def send(self, method, params=None):
        self.n += 1
        self.raw(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}))
        return self.n

    def req(self, method, params=None):
        i = self.send(method, params)
        r = self.get()
        assert r["id"] == i, r
        return r

    def call(self, tool, **args):
        """-> (text, isError)"""
        r = self.req("tools/call", {"name": tool, "arguments": args})["result"]
        return r["content"][0]["text"], r["isError"]

    def close(self):
        self.p.stdin.close()
        return self.p.wait(timeout=15)


class Integration(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name).resolve()
        self.state, self.log, self.root = self.dir / "state", self.dir / "log", self.dir / "root"
        self.policy = self.dir / "policy.toml"
        self.root.mkdir()
        self.good = POLICY.replace("{root}", str(self.root))
        (self.root / "a.txt").write_text("héllo\nworld")
        self.outside = self.dir / "outside.txt"
        self.outside.write_text("private")

    def ready(self, policy=None, **env):
        c = Client(self, self.good if policy is None else policy, **env)
        c.req("initialize")
        c.req("tools/list")
        return c

    def arrived(self):
        msgs = [json.loads(x) for x in self.log.read_text().splitlines()] if self.log.exists() else []
        return [m["params"] for m in msgs if m.get("method") == "tools/call"]

    def audit(self):
        return [json.loads(x) for x in (self.state / "audit.jsonl").read_text().splitlines()]

    def refused(self, c, code, tool, **args):
        before = len(self.arrived())
        text, failed = c.call(tool, **args)
        self.assertTrue(failed, (tool, args))
        self.assertIn(f"[{code}]", text, (tool, args))
        c.req("ping")  # The server has now read everything sent before this point.
        self.assertEqual(len(self.arrived()), before, (tool, args))

    # ---- allowed calls ---------------------------------------------------

    def test_allowed_calls_do_real_work(self):
        c = self.ready()
        self.assertEqual(c.call("read_file", path=str(self.root / "a.txt")), ("héllo\nworld", False))
        self.assertEqual(c.call("write_file", path=str(self.root / "b.txt"), text="new ✓"), ("written", False))
        self.assertEqual((self.root / "b.txt").read_text(), "new ✓")
        self.assertEqual(c.call("list_dir", path=str(self.root)), ("a.txt\nb.txt", False))
        self.assertEqual(c.call("run_command", command="echo hi there"), ("hi there\n", False))
        self.assertEqual(c.close(), 0)
        self.assertEqual([r["decision"] for r in self.audit() if r["event"] == "call"], ["allow"] * 4)

    def test_a_tools_own_error_reaches_the_client(self):
        c = self.ready()
        text, failed = c.call("read_file", path=str(self.root / "missing.txt"))
        self.assertTrue(failed)
        self.assertIn("FileNotFoundError", text)

    def test_pipelined_calls_get_their_own_answers(self):
        c = self.ready()
        want = {}
        for i in range(50):
            f = self.root / f"f{i}"
            f.write_text(f"content {i}")
            want[c.send("tools/call", {"name": "read_file", "arguments": {"path": str(f)}})] = f"content {i}"
        got = {}
        for _ in want:
            r = c.get()
            got[r["id"]] = r["result"]["content"][0]["text"]
        self.assertEqual(got, want)

    # ---- blocked calls ---------------------------------------------------

    def test_forbidden_paths(self):
        (self.root / "escape").symlink_to(self.outside)
        (self.root / "up").symlink_to(self.dir)
        c = self.ready()
        for path in [self.outside, f"{self.root}/../outside.txt", self.root / "escape", self.root / "up/outside.txt",
                     f"{self.root}-other/x", "a.txt", "~/a.txt", "", f"{self.root}/a.txt\0"]:
            self.refused(c, "argument_refused", "read_file", path=str(path))
        self.refused(c, "argument_refused", "write_file", path=str(self.outside), text="x")
        self.refused(c, "argument_refused", "read_file", path=[str(self.root / "a.txt"), str(self.outside)])
        self.refused(c, "argument_refused", "read_file", path=str(self.root / "a.txt"), Path=str(self.outside))
        self.refused(c, "argument_refused", "read_file", path=str(self.root / "a.txt"), extra=1)
        self.assertEqual(self.outside.read_text(), "private")

    def test_shell_commands(self):
        c = self.ready()
        marker = self.root / "marker"
        for cmd in ["touch marker", "echo ok; touch marker", "echo ok && touch marker", "echo ok\ntouch marker",
                    "echo $(touch marker)", "echo `touch marker`", "echo ok | tee marker", "echo ok > marker",
                    " ls", "ls\n", "LS", ""]:
            self.refused(c, "argument_refused", "run_command", command=cmd)
        self.refused(c, "argument_refused", "run_command", command={"x": "ls"})
        self.refused(c, "argument_refused", "run_command")
        self.assertFalse(marker.exists())

    def test_tools_without_a_rule(self):
        c = self.ready()
        self.refused(c, "not_permitted", "remove_tree", path=str(self.root))
        self.refused(c, "not_permitted", "Read_File", path=str(self.root / "a.txt"))

    def test_credentials(self):
        (self.root / ".env").write_text("X=1")
        (self.root / ".ssh").mkdir()
        (self.root / ".ssh/id_ed25519").write_text("k")
        (self.root / "config").write_text(f"key={AWS} end")
        c = self.ready()
        for name in [".env", ".ssh/id_ed25519", "id_rsa"]:
            self.refused(c, "argument_refused", "read_file", path=str(self.root / name))
        # A key in a permitted file is cut out of the answer; a key in a call stops the call.
        self.assertEqual(c.call("read_file", path=str(self.root / "config")),
                         ("key=[REDACTED:aws-access-key] end", False))
        self.refused(c, "secret_in_arguments", "write_file", path=str(self.root / "leak"), text=AWS)
        self.assertFalse((self.root / "leak").exists())
        c.close()
        self.assertNotIn(AWS, (self.state / "audit.jsonl").read_text())

    def test_portcullis_own_files_are_out_of_reach(self):
        self.state, self.policy = self.root / "state", self.root / "policy.toml"
        c = self.ready()
        self.refused(c, "argument_refused", "read_file", path=str(self.state / "key"))
        self.refused(c, "argument_refused", "write_file", path=str(self.policy), text="")
        self.refused(c, "argument_refused", "write_file", path=str(self.state / "approvals/x.granted"), text="9")

    def test_every_refusal_is_logged(self):
        c = self.ready()
        self.refused(c, "argument_refused", "read_file", path="/etc/hostname")
        self.refused(c, "not_permitted", "remove_tree")
        c.close()
        self.assertEqual([r["reason"] for r in self.audit() if r.get("decision") == "deny"],
                         ["argument_refused", "not_permitted"])

    # ---- malformed input -------------------------------------------------

    def test_malformed_messages_are_answered_and_never_forwarded(self):
        c = self.ready()
        call = '"method":"tools/call","params":{"name":"list_dir","arguments":{"path":"%s"}}' % self.root
        seen = len(self.log.read_text().splitlines())
        for bad in [
            "{", "null", "7", '"text"', "[]", "{}x", "\x00", b"\xff\xfe\xfd",
            b'{"jsonrpc":"2.0","id":1,"method":"ping\xff"}',
            "[" * 100_000,
            '{"jsonrpc":"2.0","id":1,' + call,
            '{"id":901,%s}' % call,
            '{"jsonrpc":2.0,"id":902,%s}' % call,
            '{"jsonrpc":"1.0","id":903,%s}' % call,
            '{"jsonrpc":"2.0","id":9.5,%s}' % call,
            '{"jsonrpc":"2.0","id":{},%s}' % call,
            '{"jsonrpc":"2.0","id":904,"method":7}',
            '{"jsonrpc":"2.0","id":905,"result":{},%s}' % call,
            '{"jsonrpc":"2.0","id":906,"method":"tools/call"}',
            '{"jsonrpc":"2.0","id":907,"method":"tools/call","params":null}',
            '{"jsonrpc":"2.0","id":908,"method":"tools/call","params":{"name":null}}',
            '{"jsonrpc":"2.0","id":909,"method":"tools/call","params":{"name":"../list_dir"}}',
            '{"jsonrpc":"2.0","id":910,"method":"tools/call","params":{"name":"list_dir","arguments":[]}}',
            '{"jsonrpc":"2.0","id":911,"method":"tools/call","params":{"name":"list_dir","arguments":null}}',
        ]:
            c.raw(bad)
            self.assertIn("error", c.get(), bad[:80])
            self.assertIsNone(c.p.poll(), bad[:80])
        c.raw("")  # blank lines are ignored
        self.assertEqual(c.call("list_dir", path=str(self.root)), ("a.txt", False))
        self.assertEqual(len(self.log.read_text().splitlines()), seen + 1)

    def test_message_cut_off_by_disconnect(self):
        c = self.ready()
        c.p.stdin.write(b'{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_d')
        self.assertEqual(c.close(), 0)
        self.assertIn("error", c.get())
        self.assertEqual(self.arrived(), [])

    def test_duplicate_request_id_is_refused_while_in_flight(self):
        c = self.ready()
        c.raw('{"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"sleep","arguments":{"seconds":1}}}')
        c.raw('{"jsonrpc":"2.0","id":"x","method":"ping"}')
        self.assertIn("already in flight", c.get()["error"]["message"])
        self.assertEqual(c.get()["result"]["content"][0]["text"], "awake")

    # ---- slow and stuck servers ------------------------------------------

    def test_a_slow_call_does_not_hold_up_others(self):
        # Portcullis has no per-call timeout: the client decides when to give up.
        c = self.ready()
        slow = c.send("tools/call", {"name": "sleep", "arguments": {"seconds": 2}})
        start = time.monotonic()
        self.assertEqual(c.call("list_dir", path=str(self.root)), ("a.txt", False))
        self.refused(c, "argument_refused", "read_file", path="/etc/hostname")
        self.assertLess(time.monotonic() - start, 1.5)
        self.assertEqual(c.get()["id"], slow)

    def test_answer_after_cancellation_is_dropped(self):
        c = self.ready()
        slow = c.send("tools/call", {"name": "sleep", "arguments": {"seconds": 0.5}})
        c.raw(json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": slow}}))
        with self.assertRaises(queue.Empty):
            c.get(timeout=1.5)
        c.req("ping")

    def test_server_that_will_not_stop_is_killed(self):
        c = self.ready(FS_IGNORE_EOF="1")
        start = time.monotonic()
        self.assertEqual(c.close(), 0)
        self.assertLess(time.monotonic() - start, 10)
        self.assertEqual(self.audit()[-1]["event"], "session_end")

    # ---- policy and state changes ----------------------------------------

    def test_policy_edits_apply_at_the_next_start_only(self):
        c = self.ready()
        self.policy.write_text("[[rule]]\ntool = '*'\naction = 'allow'\n")
        self.refused(c, "argument_refused", "read_file", path=str(self.outside))
        self.refused(c, "not_permitted", "remove_tree")
        self.policy.write_text("not toml [")
        self.refused(c, "argument_refused", "read_file", path=str(self.outside))
        self.policy.unlink()
        self.refused(c, "argument_refused", "read_file", path=str(self.outside))
        self.assertEqual(c.call("list_dir", path=str(self.root)), ("a.txt", False))
        c.close()
        c = self.ready(policy="[[rule]]\ntool = 'list_dir'\naction = 'deny'\n")
        self.refused(c, "not_permitted", "list_dir", path=str(self.root))

    def test_bad_policy_never_starts_the_server(self):
        for bad in [
            "not toml [",
            "unknown_key = 1",
            "[limits]\ncalls_per_minute = 0",
            "[[rule]]\ntool = 'x'\naction = 'maybe'",
            "[[rule]]\ntool = 'x'\naction = 'allow'\n[[rule.check]]\narg = 'p'\nwithin = ['/nonexistent-xyz']",
            "[[rule]]\ntool = 'x'\naction = 'allow'\n[[rule.check]]\narg = 'p'\nmatches = '('",
            "[secrets]\nextra_patterns = ['(']",
        ]:
            c = Client(self, bad)
            self.assertIsNone(c.get(), bad)
            self.assertEqual(c.p.wait(timeout=10), 1, bad)
        self.policy.unlink()
        c = Client(self)
        self.assertIsNone(c.get())
        self.assertEqual(c.p.wait(timeout=10), 1)
        self.assertFalse(self.log.exists())

    def test_damaged_state_refuses_calls_but_keeps_the_proxy_up(self):
        c = self.ready()
        pins, audit = self.state / "pins/fs.json", self.state / "audit.jsonl"
        saved = pins.read_text()
        pins.write_text("{")
        self.refused(c, "internal_error", "list_dir", path=str(self.root))
        pins.write_text(saved)
        self.assertEqual(c.call("list_dir", path=str(self.root)), ("a.txt", False))
        audit.write_text(audit.read_text().replace('"allow"', '"deny"'))
        last = audit.read_text().splitlines()[-1]
        audit.write_text(audit.read_text().replace(last, last.replace('"ms":', '"ms":1')))
        self.refused(c, "internal_error", "list_dir", path=str(self.root))
        self.assertIsNone(c.p.poll())


if __name__ == "__main__":
    unittest.main()
