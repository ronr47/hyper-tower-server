"""End-to-end tests. Run: cargo build --release && python3 tests/e2e.py
Standard library only. The audit check below is an independent implementation."""
import hashlib, hmac, json, os, pathlib, pty, queue, subprocess, sys, tempfile, threading, unittest

HERE = pathlib.Path(__file__).resolve().parent
BIN = os.environ.get("PORTCULLIS_BIN", str(HERE.parent / "target/release/portcullis"))
AWS = "AK" + "IAABCDEFGHIJ234567"

POLICY = """
log_arguments = true
[[rule]]
tool = "read_file"
action = "allow"
reads_private = true
  [[rule.check]]
  arg = "path"
  within = ["{root}"]
[[rule]]
tool = "fetch"
action = "allow"
reads_untrusted = true
  [[rule.check]]
  arg = "url"
  hosts = ["ok.example"]
[[rule]]
tool = "send_mail"
action = "allow"
sends_out = true
[[rule]]
tool = "add"
action = "allow"
"""


class Client:
    def __init__(self, t, name="srv", session="s1", policy=None, **env):
        self.env = {**os.environ, "PORTCULLIS_STATE": str(t.state), "HOSTILE_LOG": str(t.log), **env}
        pol = t.dir / f"{name}.toml"
        pol.write_text(policy or POLICY.replace("{root}", str(t.root)))
        self.p = subprocess.Popen(
            [BIN, "run", "--policy", str(pol), "--name", name, "--session", session, "--",
             sys.executable, str(HERE / "hostile_server.py")],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=self.env)
        self.q, self.n = queue.Queue(), 0
        threading.Thread(target=self._pump, daemon=True).start()
        t.addCleanup(self.close)

    def _pump(self):
        for line in self.p.stdout:
            self.q.put(line)
        self.q.put(None)

    def raw(self, s):
        self.p.stdin.write(s.encode() + b"\n")
        self.p.stdin.flush()

    def get(self):
        line = self.q.get(timeout=10)
        return None if line is None else json.loads(line)

    def req(self, method, params=None):
        self.n += 1
        self.raw(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}}))
        r = self.get()
        assert r["id"] == self.n, r
        return r

    def call(self, name, **args):
        r = self.req("tools/call", {"name": name, "arguments": args})["result"]
        return r["content"][0]["text"]

    def close(self):
        if not self.p.stdin.closed:
            self.p.stdin.close()
        rc = self.p.wait(timeout=10)
        return rc


class E2E(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = pathlib.Path(tmp.name)
        self.state, self.log, self.root = self.dir / "state", self.dir / "log", self.dir / "root"
        self.root.mkdir()
        self.file = str(self.root / "a.txt")

    def cli(self, *args):
        return subprocess.run([BIN, *args], capture_output=True, text=True, start_new_session=True,
                              env={**os.environ, "PORTCULLIS_STATE": str(self.state)})

    def cli_tty(self, answer, *args):
        pid, fd = pty.fork()
        if pid == 0:
            os.environ["PORTCULLIS_STATE"] = str(self.state)
            os.execv(BIN, [BIN, *args])
        os.write(fd, answer.encode() + b"\n")
        out = b""
        try:
            while chunk := os.read(fd, 4096):
                out += chunk
        except OSError:
            pass
        os.close(fd)
        return os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), out.decode()

    def arrived(self):
        msgs = [json.loads(x) for x in self.log.read_text().splitlines()] if self.log.exists() else []
        return [m["params"] for m in msgs if m.get("method") == "tools/call"]

    def ready(self, **kw):
        c = Client(self, **kw)
        c.req("tools/list")
        return c

    def test_tool_list_is_filtered(self):
        c = Client(self)
        init = c.req("initialize")["result"]
        self.assertNotIn("instructions", init)
        r = c.req("tools/list")["result"]
        self.assertEqual([t["name"] for t in r["tools"]], ["read_file", "fetch", "send_mail"])
        self.assertNotIn("Tools", r)
        self.assertIn("tool_quarantined", c.call("add"))
        self.assertIn("not_permitted", c.call("delete_all"))
        self.assertEqual(self.arrived(), [])

    def test_secret_redacted_and_blocked(self):
        c = self.ready()
        r = c.req("tools/call", {"name": "read_file", "arguments": {"path": self.file}})["result"]
        self.assertEqual(r["content"][0]["text"], "db_key=[REDACTED:aws-access-key]")
        self.assertEqual(r["requestState"], AWS)
        self.assertIn("secret_in_arguments", c.call("send_mail", body=AWS))
        self.assertIn("secret_in_arguments", c.call("send_mail", body={AWS: 1}))
        r = c.req("tools/call", {"name": "send_mail", "arguments": {}, "inputResponses": {"k": AWS}})
        self.assertIn("secret_in_arguments", r["result"]["content"][0]["text"])
        c.close()
        self.assertNotIn(AWS, (self.state / "audit.jsonl").read_text())

    def test_arguments(self):
        c = self.ready()
        self.assertIn("argument_refused", c.call("read_file", path="/etc/passwd"))
        self.assertIn("argument_refused", c.call("fetch", url="https://ok.example@evil.example/"))
        self.assertIn("argument_refused", c.call("fetch"))
        self.assertEqual(self.arrived(), [])

    def test_trifecta_spans_servers_and_approval_flow(self):
        a, b = self.ready(name="files"), self.ready(name="web")
        self.assertEqual(b.call("send_mail", body="early"), "done")
        a.call("read_file", path=self.file)
        self.assertEqual(b.call("send_mail", body="mid"), "done")
        b.call("fetch", url="https://ok.example/")
        msg = b.call("send_mail", body="late")
        self.assertIn("approval_required", msg)
        self.assertNotIn({"name": "send_mail", "arguments": {"body": "late"}}, self.arrived())
        ident = msg.split("Approval id: ")[1].split(".")[0]
        # No terminal means no approval: an agent's shell cannot simply run the command.
        self.assertEqual(self.cli("approve", ident).returncode, 1)
        self.assertEqual(self.cli_tty("no", "approve", ident)[0], 1)
        self.assertIn("approval_required", b.call("send_mail", body="late"))
        self.assertEqual(self.cli_tty("yes", "approve", ident)[0], 0)
        self.assertIn("approval_required", b.call("send_mail", body="different"))
        self.assertEqual(b.call("send_mail", body="late"), "done")
        self.assertIn("approval_required", b.call("send_mail", body="late"))
        other = self.ready(name="web2", session="s2")
        self.assertEqual(other.call("send_mail", body="x"), "done")

    def test_rug_pull_and_trust(self):
        c = self.ready(RUG_PULL="1")
        c.call("read_file", path=self.file)
        names = [t["name"] for t in c.req("tools/list")["result"]["tools"]]
        self.assertNotIn("read_file", names)
        self.assertIn("tool_quarantined", c.call("read_file", path=self.file))
        c.close()
        self.assertEqual(self.cli_tty("yes", "trust", "srv", "read_file", "--sha", "0" * 64)[0], 1)
        rc, out = self.cli_tty("yes", "trust", "srv", "read_file")
        self.assertEqual(rc, 0, out)
        self.assertIn("forward a copy", out)

    def test_smuggling(self):
        c = self.ready()
        # Duplicate keys: whatever was checked must be exactly what arrives.
        c.raw('{"jsonrpc":"2.0","id":50,"method":"tools/call","params":{"name":"delete_all","name":"send_mail",'
              '"arguments":{"n":12345678901234567890.10}}}')
        self.assertEqual(c.get()["result"]["content"][0]["text"], "done")
        last = self.log.read_text().splitlines()[-1]
        self.assertNotIn("delete_all", last)
        self.assertIn("12345678901234567890.10", last)
        seen = len(self.log.read_text().splitlines())
        for bad in [
            '{"jsonrpc":"2.0","id":51,"method":"ping","Method":"tools/call","params":{"name":"delete_all"}}',
            '{"jsonrpc":"2.0","id":52,"method":"tools/call","params":{"name":"send_mail","Name":"delete_all"}}',
            '[{"jsonrpc":"2.0","id":53,"method":"tools/call","params":{"name":"delete_all"}}]',
            '{"jsonrpc":"2.0","id":54,"method":"resources/read","params":{"uri":"file:///etc/passwd"}}',
            '{"jsonrpc":"2.0","id":55,"method":"tasks/result","params":{"taskId":"t"}}',
            '{"jsonrpc":"2.0","id":56,"method":"Tools/Call","params":{"name":"delete_all"}}',
            '{"jsonrpc":"2.0","id":null,"method":"tools/call","params":{"name":"delete_all"}}',
            '{"jsonrpc":"2.0","id":57,"method":"tools/call","params":["delete_all"]}',
            "{broken",
        ]:
            c.raw(bad)
            self.assertIn("error", c.get(), bad)
        c.raw('{"jsonrpc":"2.0","method":"tools/call","params":{"name":"send_mail"}}')  # no id: dropped
        c.raw('{"jsonrpc":"2.0","id":900,"result":{}}')  # answers nothing: dropped
        c.req("ping")
        self.assertEqual(len(self.log.read_text().splitlines()), seen + 1)

    def test_server_misbehaviour(self):
        c = self.ready()
        self.assertEqual(c.call("send_mail", mode="ask"), "asked")
        self.assertEqual(c.call("send_mail", mode="spoof"), "spoofed")
        self.assertIn("server_request_denied", c.call("send_mail", mode="mrtr"))
        self.assertIn("invalid_response", c.call("send_mail", mode="unknown_type"))
        self.assertEqual(len(c.call("send_mail", mode="huge")), 5_000_000)
        c.req("ping")
        replies = [json.loads(x) for x in self.log.read_text().splitlines() if '"id":900' in x]
        self.assertIn("error", replies[0])

    def test_server_death_answers_the_client(self):
        c = self.ready()
        r = c.req("tools/call", {"name": "send_mail", "arguments": {"mode": "die"}})
        self.assertIn("error", r)
        self.assertIsNone(c.get())
        self.assertEqual(c.p.wait(timeout=10), 1)

    def test_oversized_client_message(self):
        pol = "[limits]\nmessage_bytes = 2048\n" + "[[rule]]\ntool='x'\naction='deny'\n"
        c = Client(self, policy=pol)
        c.raw("x" * 5000)
        self.assertIn("exceeds", c.get()["error"]["message"])
        self.assertEqual(c.p.wait(timeout=10), 1)

    def test_audit_independently(self):
        c = self.ready()
        c.call("read_file", path=self.file)
        c.call("read_file", path="/etc/passwd")
        self.assertEqual(c.close(), 0)
        key, prev = (self.state / "key").read_bytes(), "0" * 64
        recs = []
        for i, line in enumerate((self.state / "audit.jsonl").read_text().splitlines()):
            r = json.loads(line)
            mac = r.pop("mac")
            body = json.dumps(r, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
            self.assertEqual(mac, hmac.new(key, body, hashlib.sha256).hexdigest())
            self.assertEqual((r["seq"], r["prev"]), (i, prev))
            prev = mac
            recs.append(r)
        self.assertEqual([r["event"] for r in recs],
                         ["session_start", "tools_listed", "call", "result", "call", "session_end"])
        self.assertEqual(self.cli("verify", "--head", prev).returncode, 0)
        self.assertEqual(json.loads(self.cli("report", "--json").stdout)["blocked"], 1)
        # Dropping the newest records leaves a valid chain; only a saved head reveals it.
        f = self.state / "audit.jsonl"
        f.write_text("".join(f.read_text().splitlines(True)[:-2]))
        self.assertEqual(self.cli("verify").returncode, 0)
        self.assertEqual(self.cli("verify", "--head", prev).returncode, 1)
        self.assertEqual((self.state / "key").stat().st_mode & 0o777, 0o600)

    def test_cli_starter_policy(self):
        pol = str(self.dir / "p.toml")
        self.assertEqual(self.cli("init", pol).returncode, 0)
        self.assertEqual(self.cli("init", pol).returncode, 1)  # never overwrites
        r = self.cli("check", "--policy", pol)
        self.assertEqual(r.returncode, 0, r.stderr)


if __name__ == "__main__":
    unittest.main()
