"""Unit/regression tests on FIXTURES (fake LLM server, fake specsh). Not live acceptance.

Run: python3 -m unittest discover -s linum_agent/tests -p 'test_unit*.py' -v
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import sys
import time
import unittest
from unittest import mock

from linum_agent.config import RoleModel, Settings
from linum_agent.engine import SovereignEngine
from linum_agent.models import ALL_AGENTS, AgentId, TaskState

from .fixtures import FakeLLM, clean_env, make_repo, rmtree, tmpdir, write_fake_specsh

BAD = "def add(a, b):\n    return a - b\n"
GOOD = "def add(a, b):\n    return a + b\n"
TEST = "import unittest\nfrom calc import add\n\nclass T(unittest.TestCase):\n    def test_add(self):\n" \
       "        self.assertEqual(add(2, 3), 5)\n"
PASS = json.dumps({"verdict": "PASS", "objections": [], "evidence": ["checked diff and exit codes"]})


def responder(overrides=None):
    overrides = overrides or {}

    def r(agent: str, user: str) -> str:
        reviewing = '"verdict": "PASS|VETO|BLOCK"' in user
        if agent in overrides and (reviewing or agent in ("A01_ARCHITECT", "A02_ENGINEER")):
            v = overrides[agent]
            return v(user) if callable(v) else v
        if reviewing:
            return PASS
        if agent == "A01_ARCHITECT":
            return json.dumps({"plan": "change subtraction to addition in add()", "steps": ["edit calc.py"]})
        if agent == "A02_ENGINEER":
            return json.dumps({"summary": "fix add", "files": [{"path": "calc.py", "content": GOOD}]})
        return PASS
    return r


class EngineCase(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tmpdir()
        self.env = mock.patch.dict(os.environ, {**clean_env(), "FAKE_SPECSH_BASE": str(self.tmp / "branches"),
                                                "REAL_SPECSH": shutil.which("specsh") or ""}, clear=True)
        self.env.start()
        self.repo = make_repo(self.tmp / "repo", {"calc.py": BAD, "test_calc.py": TEST})
        self.fake = None

    def tearDown(self) -> None:
        if self.fake:
            self.fake.close()
        self.env.stop()
        rmtree(self.tmp)

    def engine(self, resp=None, build="python3 -m py_compile calc.py", test="python3 -m unittest -q test_calc",
               model="fixture-model", served=None, returned=None, rounds=1) -> SovereignEngine:
        self.fake = FakeLLM(resp or responder(), model=served or model, returned_model=returned)
        s = Settings(repo_root=self.repo, state_dir=self.tmp / "state", specsh_bin=write_fake_specsh(self.tmp),
                     default_model=RoleModel("llama-cpp", self.fake.endpoint, model), build_cmd=build,
                     test_cmd=test, max_repair_rounds=rounds)
        eng = SovereignEngine(s)
        eng.specsh.branch_base = self.tmp / "branches"
        return eng

    def run_task(self, eng: SovereignEngine):
        t = eng.create_task("fix add", "add(a, b) must return a + b", ["calc.py"])
        return eng.run(t.task_id)

    def repo_text(self) -> str:
        return (self.repo / "calc.py").read_text()


class PipelineTests(EngineCase):
    def test_happy_path_six_agents_five_reviews_then_operator_commit(self) -> None:
        eng = self.engine()
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        self.assertEqual(self.repo_text(), BAD, "repo must be untouched before approval")
        called = {c["agent"] for c in self.fake.calls}
        self.assertEqual(called, {a.value for a in ALL_AGENTS})
        self.assertEqual(len({c["system"] for c in self.fake.calls}), 6, "each agent has its own identity prompt")
        self.assertEqual(sorted(r.reviewer.value for r in t.reviews),
                         sorted(a.value for a in ALL_AGENTS if a != AgentId.ENGINEER))
        self.assertEqual(self.fake.max_active, 1, "single slot: requests serialized")
        with self.assertRaises(RuntimeError):
            eng.approve(t.task_id, "op", "0" * 64)
        t = eng.approve(t.task_id, "op", t.candidate_hash)
        self.assertEqual(t.state, TaskState.COMMITTED, t.blocked_reason)
        self.assertEqual(self.repo_text(), GOOD)
        self.assertFalse((eng.specsh.branch_base / t.branch_id).exists(), "exec branch discarded after commit")
        ok, n, err = eng.ledger.verify(eng.settings.ledger_path)
        self.assertTrue(ok, err)

    def test_compiler_failure_fails_after_repairs_and_rolls_back(self) -> None:
        t = self.run_task(self.engine(build="false"))
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("build failed", t.blocked_reason)
        self.assertTrue(t.rollback_verified)
        self.assertEqual(self.repo_text(), BAD)

    def test_test_failure(self) -> None:
        eng = self.engine(responder({"A02_ENGINEER": json.dumps({"files": [{"path": "calc.py", "content": BAD}]})}))
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("test failed", t.blocked_reason)

    def test_reviewer_veto_blocks_promotion(self) -> None:
        veto = json.dumps({"verdict": "VETO", "objections": ["unsafe"], "evidence": ["x"]})
        t = self.run_task(self.engine(responder({"A04_AUDITOR": veto})))
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("veto_by:A04_AUDITOR", t.blocked_reason)

    def test_stale_reviews_invalidated_when_candidate_changes(self) -> None:
        n = {"eng": 0, "aud": 0}

        def eng_resp(_):
            n["eng"] += 1
            return json.dumps({"files": [{"path": "calc.py", "content": GOOD + "#" * n["eng"] + "\n"}]})

        def aud_resp(_):
            n["aud"] += 1
            return json.dumps({"verdict": "VETO" if n["aud"] == 1 else "PASS", "objections": ["style"]})
        eng = self.engine(responder({"A02_ENGINEER": eng_resp, "A04_AUDITOR": aud_resp}))
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        self.assertEqual(len(t.reviews), 5)
        self.assertTrue(all(r.candidate_hash == t.candidate_hash for r in t.reviews))
        self.assertIn("reviews_invalidated", [e["event_type"] for e in eng.ledger.entries(500)])

    def test_malformed_architect_response_blocks(self) -> None:
        t = self.run_task(self.engine(responder({"A01_ARCHITECT": "I think we should..."})))
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("malformed", t.blocked_reason)

    def test_malformed_reviewer_response_is_block_verdict(self) -> None:
        t = self.run_task(self.engine(responder({"A05_MATHEMATICIAN": "looks fine to me"})))
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("block_by:A05_MATHEMATICIAN", t.blocked_reason)

    def test_model_substitution_rejected(self) -> None:
        t = self.run_task(self.engine(returned="some-other-model"))
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("MODEL_SUBSTITUTED", t.blocked_reason)

    def test_model_admission_rejection(self) -> None:
        t = self.run_task(self.engine(model="qwen3-8b", served="different-model"))
        self.assertEqual(t.state, TaskState.DENIED)
        self.assertIn("model_not_served", t.blocked_reason)
        self.assertEqual(self.fake.calls, [], "no inference after denied admission")

    def test_sandbox_unavailable_blocks_without_host_fallback(self) -> None:
        with mock.patch.dict(os.environ, {"FAKE_SANDBOX_BLOCKED": "1"}):
            t = self.run_task(self.engine())
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("sandbox_unavailable", t.blocked_reason)
        self.assertEqual(self.repo_text(), BAD)

    def test_unscoped_patch_rejected(self) -> None:
        bad = json.dumps({"files": [{"path": "../escape.py", "content": "x"}]})
        t = self.run_task(self.engine(responder({"A02_ENGINEER": bad})))
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("parent traversal", t.blocked_reason)
        self.assertFalse((self.tmp / "escape.py").exists())

    def test_source_change_after_review_blocks_promotion(self) -> None:
        eng = self.engine()
        t = self.run_task(eng)
        (self.repo / "calc.py").write_text(BAD + "# operator edit\n")
        t = eng.approve(t.task_id, "op", t.candidate_hash)
        self.assertEqual(t.state, TaskState.BLOCKED)
        self.assertIn("changed since baseline", t.transitions[-1].reason)

    def test_operator_reject_rolls_back_verified(self) -> None:
        eng = self.engine()
        t = self.run_task(eng)
        t = eng.reject(t.task_id, "op")
        self.assertEqual(t.state, TaskState.ROLLED_BACK)
        self.assertTrue(t.rollback_verified)
        self.assertEqual(self.repo_text(), BAD)

    def test_cancel_marks_interrupted(self) -> None:
        eng = self.engine()
        eng.cancel_event.set()
        t = self.run_task(eng)
        self.assertEqual(t.state, TaskState.INTERRUPTED)

    def test_process_interruption_detected_and_resumed(self) -> None:
        eng = self.engine()
        t = eng.create_task("fix add", "add must add", ["calc.py"])
        from linum_agent.fsm import transition_task
        transition_task(eng.store, t, TaskState.DISCOVERING, "simulated start")
        holder = subprocess.Popen([sys.executable, "-c",
                                   "import fcntl,os,sys,time;fd=os.open(sys.argv[1],os.O_RDWR|os.O_CREAT,0o600);"
                                   "fcntl.flock(fd,fcntl.LOCK_EX);print('locked',flush=True);time.sleep(60)",
                                   str(eng.store.state_dir / f"{t.task_id}.lock")], stdout=subprocess.PIPE, text=True)
        self.assertEqual(holder.stdout.readline().strip(), "locked")
        self.assertEqual(eng.recover(), [], "a live owner must not be marked interrupted")
        os.kill(holder.pid, signal.SIGKILL)
        holder.wait()
        time.sleep(0.1)
        self.assertEqual(eng.recover(), [t.task_id])
        self.assertEqual(eng.store.load(t.task_id).state, TaskState.INTERRUPTED)
        t = eng.run(t.task_id)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)


if __name__ == "__main__":
    unittest.main()
