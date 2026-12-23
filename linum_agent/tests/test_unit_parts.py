"""Unit tests for individual modules (policy, tools, scheduler, reviews, ledger, admission,
snapshot). Fixtures only; the snapshot test uses the real specsh binary (no sandbox needed)."""

from __future__ import annotations

import shutil
import threading
import time
import unittest
from pathlib import Path

from linum_agent.admission import ProviderSpec, check_admission
from linum_agent.ledger import AuditLedger, redact_secrets, scan_for_secrets
from linum_agent.models import AgentId, ReviewRecord, Verdict
from linum_agent.policy import ScopeViolation, check_write_scope, resolve_in_repo
from linum_agent.review import evaluate_reviews, parse_review
from linum_agent.scheduler import InferenceGate, QueueRejected
from linum_agent.specsh import Specsh
from linum_agent.tools import validate_args
from linum_agent.txn import Transaction

from .fixtures import make_repo, rmtree, tmpdir


class PolicyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tmpdir()
        self.repo = make_repo(self.tmp / "repo", {"src/a.py": "x", ".git/config": "c", "keep/.env": "S=1"})

    def tearDown(self) -> None:
        rmtree(self.tmp)

    def test_unauthorized_filesystem_access(self) -> None:
        (self.tmp / "outside.txt").write_text("secret")
        (self.repo / "link").symlink_to(self.tmp)
        for bad in ["../x", "/etc/passwd", "src/../../x", "link/outside.txt", "", "a\x00b"]:
            with self.assertRaises(ScopeViolation, msg=bad):
                resolve_in_repo(self.repo, bad)
        for bad in [".git/config", "keep/.env", "other.py"]:
            with self.assertRaises(ScopeViolation, msg=bad):
                check_write_scope(self.repo, bad, ["src", ".git", "keep"] if bad != "other.py" else ["src"])
        self.assertEqual(check_write_scope(self.repo, "src/a.py", ["src"]), (self.repo / "src/a.py").resolve())
        with self.assertRaises(ScopeViolation):
            check_write_scope(self.repo, "src/a.py", [])

    def test_invalid_tool_arguments(self) -> None:
        self.assertIn("unknown tool", validate_args("rm_rf", {}))
        self.assertIn("missing required", validate_args("read_file", {}))
        self.assertIn("non-empty str", validate_args("read_file", {"path": 3}))
        self.assertIn("unexpected", validate_args("read_file", {"path": "a", "cmd": "x"}))
        self.assertIn("must be an object", validate_args("read_file", ["a"]))
        self.assertIn("unexpected", validate_args("compile", {"cmd": "rm -rf /"}))
        self.assertIsNone(validate_args("propose_patch", {"path": "a", "content": "b"}))


class SchedulerTests(unittest.TestCase):
    def test_single_slot_serializes_and_bounds_queue(self) -> None:
        gate = InferenceGate(slots=1, max_queue=3, wait_s=5)
        active, peak, lock = [0], [0], threading.Lock()

        def work(i: int) -> None:
            with gate.acquire(f"t{i}"):
                with lock:
                    active[0] += 1
                    peak[0] = max(peak[0], active[0])
                time.sleep(0.05)
                with lock:
                    active[0] -= 1
        ts = [threading.Thread(target=work, args=(i,)) for i in range(3)]
        for t in ts:
            t.start()
        for t in ts:
            t.join()
        self.assertEqual(peak[0], 1)
        self.assertEqual(gate.max_observed_running, 1)
        full = InferenceGate(slots=1, max_queue=1, wait_s=0.2)
        with full.acquire("a"):
            got = []
            th = threading.Thread(target=lambda: got.append(self._try(full, "b")))
            th.start()
            time.sleep(0.05)
            with self.assertRaises(QueueRejected) as cm:
                with full.acquire("c"):
                    pass
            self.assertEqual(cm.exception.code, "QUEUE_FULL")
            th.join()
            self.assertEqual(got, ["QUEUE_TIMEOUT"])

    @staticmethod
    def _try(gate: InferenceGate, t: str) -> str:
        try:
            with gate.acquire(t):
                return "ok"
        except QueueRejected as exc:
            return exc.code


class ReviewTests(unittest.TestCase):
    def recs(self, **over):
        out = []
        for a in AgentId:
            v = over.get(a.name, Verdict.PASS)
            out.append(ReviewRecord("t", "b", "c", a, v, ["e"], [] if v == Verdict.PASS else ["o"]))
        return out

    def test_rules(self) -> None:
        self.assertEqual(evaluate_reviews(self.recs(), AgentId.ENGINEER, "b", "c", True)[1], "APPROVED_5_OF_5_PASS")
        self.assertEqual(evaluate_reviews(self.recs(ENGINEER=Verdict.VETO), AgentId.ENGINEER, "b", "c", True)[1],
                         "APPROVED_5_OF_5_PASS", "author vote ignored")
        self.assertIn("veto_by:A04", evaluate_reviews(self.recs(AUDITOR=Verdict.VETO), AgentId.ENGINEER, "b", "c", True)[1])
        self.assertIn("block_by:A05", evaluate_reviews(self.recs(MATHEMATICIAN=Verdict.BLOCK), AgentId.ENGINEER,
                                                         "b", "c", True)[1])
        missing = [r for r in self.recs() if r.reviewer != AgentId.COMPILER]
        self.assertIn("missing_reviewers:A03_COMPILER", evaluate_reviews(missing, AgentId.ENGINEER, "b", "c", True)[1])
        self.assertIn("missing_reviewers", evaluate_reviews(self.recs(), AgentId.ENGINEER, "b", "NEW", True)[1],
                      "stale reviews for another candidate do not count")
        self.assertEqual(evaluate_reviews(self.recs(), AgentId.ENGINEER, "b", "c", False)[1],
                         "execution_checks_not_passed")

    def test_parse_review(self) -> None:
        self.assertEqual(parse_review(None)[0], Verdict.BLOCK)
        self.assertEqual(parse_review({"verdict": "maybe"})[0], Verdict.BLOCK)
        self.assertEqual(parse_review({"verdict": "pass"})[0], Verdict.PASS)
        self.assertEqual(parse_review({"verdict": "VETO"})[1], ["VETO without stated objection"])


class LedgerTests(unittest.TestCase):
    def test_chain_permissions_secrets_and_tamper_detection(self) -> None:
        tmp = tmpdir()
        try:
            path = tmp / "l" / "ledger.jsonl"
            led = AuditLedger(path)
            token = "".join(["g", "h", "p", "_"]) + "A" * 30  # synthetic, assembled at runtime
            led.append("x", {"note": f"api_key={'z' * 12} and {token}", "big": "y" * 9000})
            led.append("y", {"n": 1})
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(path.parent.stat().st_mode & 0o777, 0o700)
            text = path.read_text()
            self.assertNotIn(token, text)
            self.assertIn("[REDACTED_SECRET]", text)
            self.assertIn("truncated len=9000", text)
            self.assertEqual(AuditLedger.verify(path)[:2], (True, 2))
            path.write_text(text.replace('"n":1', '"n":2'))
            self.assertFalse(AuditLedger.verify(path)[0])
            self.assertTrue(scan_for_secrets(token))
            self.assertEqual(redact_secrets({"k": [token]}), {"k": ["[REDACTED_SECRET]"]})
        finally:
            rmtree(tmp)


class AdmissionTests(unittest.TestCase):
    def test_static_policy_rejections(self) -> None:
        spec = ProviderSpec("hyper-tower", "http://127.0.0.1:18080", "qwen3-8b")
        self.assertTrue(check_admission(spec, env={})[0])
        self.assertIn("proxy_env_present", check_admission(spec, env={"HTTPS_PROXY": "http://p:1"})[1])
        remote = ProviderSpec("hyper-tower", "http://api.example.com", "qwen3-8b")
        self.assertIn("non_loopback_endpoint", check_admission(remote, env={})[1])
        self.assertIn("unsupported_provider", check_admission(ProviderSpec("cloud", spec.endpoint, "m"), env={})[1])
        self.assertIn("insufficient_ctx", check_admission(spec, env={}, reported_ctx=100)[1])


@unittest.skipUnless(shutil.which("specsh"), "real specsh binary required")
class SnapshotTests(unittest.TestCase):
    def test_snapshot_verified_then_corruption_detected(self) -> None:
        tmp = tmpdir()
        try:
            repo = make_repo(tmp / "repo", {"src/a.rs": "fn a() {}\n", "b.txt": "bee\n"})
            staging = tmp / "staging"
            staging.mkdir()
            txn = Transaction(repo, Specsh(Path(shutil.which("specsh")), staging), staging, "task_snap", ["src", "b.txt"])
            base = txn.baseline(["src/a.rs", "b.txt"])
            ev = txn.snapshot_and_verify(base, tmp)
            self.assertTrue(ev.verified, ev.detail)
            img = Path(ev.image)
            data = bytearray(img.read_bytes())
            data[data.rfind(b"fn a")] ^= 0xFF
            img.write_bytes(bytes(data))
            bad = txn.verify_image(img, base)
            self.assertFalse(bad.verified)
            self.assertIn("corrupt", bad.detail)
            self.assertEqual((repo / "src/a.rs").read_text(), "fn a() {}\n", "repo never touched by restore")
        finally:
            rmtree(tmp)


if __name__ == "__main__":
    unittest.main()
