"""Regression tests for the hardening increment: read policy, bounded discovery, dependency
inspection, inference transport (redirect/deadline/cancel/stream), token budget, deterministic
gates and the candidate manifest. Fixtures only."""

from __future__ import annotations

import json
import threading
import time
import unittest

from linum_agent.budget import BudgetError, fit
from linum_agent.deps import inspect_dependencies
from linum_agent.inference import InferenceError, complete, probe_server
from linum_agent.models import TaskState
from linum_agent.policy import (
    ScopeViolation,
    check_write_scope,
    iter_repo_files,
    resolve_for_read,
)

from .fixtures import FakeLLM, make_repo, rmtree, tmpdir
from .test_unit import GOOD, EngineCase, responder

MSG = [{"role": "system", "content": "You are A04_AUDITOR: x"}, {"role": "user", "content": "hi"}]


class ReadPolicyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tmpdir()
        self.repo = make_repo(self.tmp / "repo", {
            "src/a.py": "x = 1\n", "configuration_keys/server_private": "k", ".env": "A=1", "certs/tls.pem": "p",
            "home/id_ed25519": "k", "target/debug/out.txt": "o", "lib/x.pyc": "b", "notes/db_secret.txt": "s",
            ".claude/worktrees/w/a.py": "w", "src/creds.py": "TOKEN = '" + "".join(["g", "h", "p", "_"]) + "Z" * 30 + "'\n"})
        (self.repo / "src/key_link").symlink_to(self.repo / "configuration_keys/server_private")

    def tearDown(self) -> None:
        rmtree(self.tmp)

    def test_secrets_artifacts_and_worktrees_never_listed_or_read(self) -> None:
        files, _ = iter_repo_files(self.repo, limit=1000)
        self.assertEqual(files, ["src/a.py", "src/creds.py"])
        for bad in ["configuration_keys/server_private", ".env", "certs/tls.pem", "home/id_ed25519",
                    "target/debug/out.txt", "lib/x.pyc", "notes/db_secret.txt", ".claude/worktrees/w/a.py",
                    "src/key_link"]:
            with self.assertRaises(ScopeViolation, msg=bad):
                resolve_for_read(self.repo, bad)
        with self.assertRaises(ScopeViolation):
            check_write_scope(self.repo, "configuration_keys/new", ["configuration_keys"])

    def test_bounded_depth(self) -> None:
        deep = "/".join(f"d{i}" for i in range(30)) + "/f.txt"
        make_repo(self.repo, {deep: "x"})
        files, truncated = iter_repo_files(self.repo, limit=1000, max_depth=24)
        self.assertTrue(truncated)
        self.assertNotIn(deep, files)


class DependencyTests(unittest.TestCase):
    def test_manifests_parsed_and_errors_reported(self) -> None:
        tmp = tmpdir()
        try:
            repo = make_repo(tmp / "r", {
                "Cargo.toml": '[package]\nname="x"\n[dependencies]\nserde = { version = "1", features=["derive"] }\n'
                              'libc = "0.2"\n[dev-dependencies]\ntempfile = "3"\n',
                "tools/requirements.txt": "requests>=2.31 ; python_version>'3'\n# c\n-e .\nrich\n",
                "web/package.json": json.dumps({"dependencies": {"left-pad": "^1.3.0"}}),
                "go/go.mod": "module m\nrequire (\n\tgolang.org/x/sys v0.20.0\n)\nrequire github.com/a/b v1.2.3\n",
                "bad/Cargo.toml": "[dependencies\n"})
            rows, errors = inspect_dependencies(repo)
            text = "\n".join(rows)
            for want in ["Cargo.toml\tcargo\tdependencies\tserde\tversion=1", "Cargo.toml\tcargo\tdependencies\tlibc\t0.2",
                         "dev-dependencies\ttempfile", "tools/requirements.txt\tpython\trequirements\trequests\t>=2.31",
                         "requirements\trich\t*", "web/package.json\tnpm\tdependencies\tleft-pad\t^1.3.0",
                         "go/go.mod\tgo\trequire\tgolang.org/x/sys\tv0.20.0", "github.com/a/b\tv1.2.3"]:
                self.assertIn(want, text)
            self.assertEqual(len(errors), 1)
            self.assertIn("bad/Cargo.toml", errors[0])
        finally:
            rmtree(tmp)


class TransportTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fake = FakeLLM(lambda a, u: json.dumps({"ok": True}))

    def tearDown(self) -> None:
        self.fake.close()

    def test_streaming_deltas_and_probe_facts(self) -> None:
        seen = []
        res = complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 50, 10, 16384, None, seen.append)
        self.assertTrue(res.streamed)
        self.assertEqual("".join(seen), res.content)
        self.assertEqual(res.finish_reason, "stop")
        facts = probe_server("llama-cpp", self.fake.endpoint)
        self.assertEqual((facts.context_capacity, facts.slot_ctx, facts.props_ctx), (16384, 16384, 16384))

    def test_redirect_rejected_never_followed(self) -> None:
        other = FakeLLM(lambda a, u: "{}")
        try:
            self.fake.redirect_to = f"{other.endpoint}/v1/chat/completions"
            with self.assertRaises(InferenceError) as cm:
                complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 10, 5)
            self.assertEqual(cm.exception.code, "REDIRECT_REJECTED")
            self.assertEqual(other.calls, [])
        finally:
            other.close()

    def test_total_deadline_not_per_read(self) -> None:
        self.fake.stream_delay = 0.4  # every chunk arrives well within any per-read timeout
        t0 = time.monotonic()
        with self.assertRaises(InferenceError) as cm:
            complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 10, 1.0)
        self.assertEqual(cm.exception.code, "DEADLINE_EXCEEDED")
        self.assertLess(time.monotonic() - t0, 1.8)

    def test_cancel_mid_stream(self) -> None:
        self.fake.stream_delay = 0.5
        ev = threading.Event()
        threading.Timer(0.3, ev.set).start()
        t0 = time.monotonic()
        with self.assertRaises(InferenceError) as cm:
            complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 10, 30, None, ev)
        self.assertEqual(cm.exception.code, "CANCELLED")
        self.assertLess(time.monotonic() - t0, 1.5)

    def test_truncated_stream_and_streamed_substitution(self) -> None:
        self.fake.truncate_stream = True
        with self.assertRaises(InferenceError) as cm:
            complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 10, 5)
        self.assertEqual(cm.exception.code, "MALFORMED_RESPONSE")
        self.fake.truncate_stream, self.fake.returned_model = False, "other"
        with self.assertRaises(InferenceError) as cm:
            complete("llama-cpp", self.fake.endpoint, "fixture-model", MSG, 10, 5)
        self.assertEqual(cm.exception.code, "MODEL_SUBSTITUTED")


class BudgetTests(unittest.TestCase):
    def test_fit(self) -> None:
        self.assertEqual(fit(700, 1000, 16384).max_tokens, 700)
        self.assertEqual(fit(700, 16000, 16384).max_tokens, 320)
        with self.assertRaises(BudgetError) as cm:
            fit(700, 16300, 16384)
        self.assertEqual(cm.exception.code, "CONTEXT_OVERFLOW")
        self.assertFalse(fit(700, None, 16384).verified)


class EngineKernelTests(EngineCase):
    def test_budget_reduces_and_overflow_blocks(self) -> None:
        eng = self.engine()
        self.fake.prompt_tokens = 16000
        self.run_task(eng)
        self.assertTrue(all(m is not None and m <= 320 for m in self.fake.max_tokens_seen))
        self.fake.prompt_tokens = 16380
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("CONTEXT_OVERFLOW", t.blocked_reason)

    def test_secret_in_candidate_blocked_by_gate_before_any_review(self) -> None:
        leak = json.dumps({"files": [{"path": "calc.py", "content": GOOD + "KEY = '" + "".join(["s", "k", "-"]) + "a" * 32 + "'\n"}]})
        eng = self.engine(responder({"A02_ENGINEER": leak}))
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("deterministic gate", t.blocked_reason)
        self.assertEqual([c for c in self.fake.calls if '"verdict"' in c["user"]], [], "no votes were requested")
        self.assertIn("security_gate", [e["event_type"] for e in eng.ledger.entries(500)])

    def test_manifest_binds_candidate_and_tamper_blocks_promotion(self) -> None:
        eng = self.engine()
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        for f in ("transaction_id", "snapshot_hash", "candidate_manifest_hash"):
            self.assertTrue(getattr(t, f), f)
        self.assertEqual((t.build_evidence["exit_code"], t.test_evidence["exit_code"]), (0, 0))
        self.assertEqual(t.build_evidence["candidate_hash"], t.candidate_hash)
        t.test_evidence = {**t.test_evidence, "exit_code": 0, "sha256": "0" * 64}
        eng.store.save(t)
        t = eng.approve(t.task_id, "op", t.candidate_hash)
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("manifest", t.transitions[-1].reason)
        self.assertNotIn("a + b", self.repo_text())

    def test_cancel_during_inference_interrupts_task(self) -> None:
        eng = self.engine()
        self.fake.stream_delay = 0.3
        threading.Timer(0.6, eng.cancel_event.set).start()
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.INTERRUPTED, t.blocked_reason)
        self.assertIn("CANCELLED", t.blocked_reason)

    def test_shared_model_disclosed(self) -> None:
        eng = self.engine()
        self.run_task(eng)
        kinds = [e["event_type"] for e in eng.ledger.entries(500)]
        self.assertIn("model_disclosure", kinds)
        inf = [e for e in eng.ledger.entries(500) if e["event_type"] == "agent_inference"]
        self.assertTrue(inf and all(e["payload"]["shared_model_pass"] for e in inf))


if __name__ == "__main__":
    unittest.main()
