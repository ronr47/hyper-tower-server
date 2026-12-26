"""LIVE acceptance tests: real llama-server inference and the real specsh binary.

Opt-in: LINUM_LIVE=1 python3 -m unittest linum_agent.tests.test_live -v
Env: LINUM_ENDPOINT (default http://127.0.0.1:18080), LINUM_MODEL (default qwen3-8b),
     SPECSH_BIN (a specsh with --exec). A missing dependency is reported as a skip with the
     reason BLOCKED:<why>; nothing is simulated here.
"""

from __future__ import annotations

import json
import os
import unittest
from pathlib import Path
from unittest import mock

from linum_agent.agents import parse_json_object
from linum_agent.config import RoleModel, Settings
from linum_agent.engine import SovereignEngine
from linum_agent.models import ALL_AGENTS, TaskState

from .fixtures import clean_env, make_repo, rmtree, tmpdir

LIVE = os.environ.get("LINUM_LIVE") == "1"
ENDPOINT = os.environ.get("LINUM_ENDPOINT", "http://127.0.0.1:18080")
MODEL = os.environ.get("LINUM_MODEL", "qwen3-8b")
RESULTS = Path(os.environ.get("LINUM_LIVE_RESULTS", "")) if os.environ.get("LINUM_LIVE_RESULTS") else None


def record(name: str, data: dict) -> None:
    if RESULTS:
        RESULTS.mkdir(parents=True, exist_ok=True)
        (RESULTS / f"{name}.json").write_text(json.dumps(data, indent=2, default=str), encoding="utf-8")


@unittest.skipUnless(LIVE, "live tests are opt-in (LINUM_LIVE=1)")
class LiveTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tmpdir()
        self.env = mock.patch.dict(os.environ, clean_env(), clear=True)
        self.env.start()
        self.repo = make_repo(self.tmp / "repo", {
            "calc.py": "def add(a, b):\n    return a - b\n",
            "test_calc.py": "import unittest\nfrom calc import add\n\n\nclass T(unittest.TestCase):\n"
                            "    def test_add(self):\n        self.assertEqual(add(2, 3), 5)\n"})
        spec = os.environ.get("SPECSH_BIN")
        self.settings = Settings(repo_root=self.repo, state_dir=self.tmp / "state",
                                 specsh_bin=Path(spec) if spec else None,
                                 default_model=RoleModel("hyper-tower", ENDPOINT, MODEL),
                                 build_cmd="python3 -m py_compile calc.py",
                                 test_cmd="python3 -m unittest -q test_calc", max_repair_rounds=1)
        self.eng = SovereignEngine(self.settings)

    def tearDown(self) -> None:
        self.env.stop()
        rmtree(self.tmp)

    def admit(self) -> None:
        failures = self.eng.admit_models()
        if failures:
            self.skipTest(f"BLOCKED: admission denied: {failures}")

    def test_live_admission_and_vxnqr_snapshot(self) -> None:
        self.admit()
        dec = next(iter(self.eng.admissions.values()))
        record("admission", {"passed": dec.passed, "facts": dec.facts.__dict__, "receipt": dec.vxnqr_receipt,
                             "receipt_kind": dec.receipt_kind, "checks": dec.vxnqr_checks})
        self.assertTrue(dec.passed)
        self.assertIn(MODEL, dec.facts.model_ids)
        self.assertTrue(dec.facts.context_capacity and dec.facts.context_capacity > 0)
        self.assertIn("not bound", dec.receipt_kind)

    def test_live_each_agent_real_inference(self) -> None:
        self.admit()
        out = {}
        for agent in ALL_AGENTS:
            self.eng.agents[agent].begin_task("live-probe")
            res = self.eng.agents[agent].ask(
                'State your role id and one risk you check for. Return {"role": "...", "risk": "..."}.', 120)
            obj = parse_json_object(res.content)
            out[agent.value] = {"model": res.model_id, "latency_ms": res.latency_ms, "prompt_tokens": res.prompt_tokens,
                                "completion_tokens": res.completion_tokens, "tok_s": res.throughput_tok_s,
                                "context_capacity": res.context_capacity, "parsed": obj}
            self.assertEqual(res.model_id, MODEL, "no substitution")
            self.assertGreater(res.completion_tokens or 0, 0)
        record("agents", out)
        self.assertEqual(self.eng.gate.max_observed_running, 1)
        ok, n, err = self.eng.ledger.verify(self.settings.ledger_path)
        self.assertTrue(ok, err)
        self.assertGreaterEqual(n, 7)

    def test_live_full_pipeline(self) -> None:
        if not self.eng.specsh.supports_exec():
            self.skipTest(f"BLOCKED: specsh at {self.eng.specsh.binary} lacks --exec (set SPECSH_BIN)")
        t = self.eng.create_task("fix add", "add(a, b) must return a + b; keep the signature.", ["calc.py"])
        t = self.eng.run(t.task_id)
        record("pipeline", {"state": t.state.value, "reason": t.blocked_reason,
                            "transitions": [x.__dict__ for x in t.transitions],
                            "reviews": [{"reviewer": r.reviewer.value, "verdict": r.verdict.value,
                                         "objections": r.material_objections} for r in t.reviews],
                            "candidate_hash": t.candidate_hash, "rollback_verified": t.rollback_verified})
        self.assertEqual((self.repo / "calc.py").read_text(), "def add(a, b):\n    return a - b\n",
                         "repository untouched without operator approval")
        if t.state == TaskState.BLOCKED and "sandbox" in t.blocked_reason:
            self.skipTest(f"BLOCKED: specsh sandbox unavailable on this host: {t.blocked_reason}")
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        t = self.eng.approve(t.task_id, "live-test-operator", t.candidate_hash)
        self.assertEqual(t.state, TaskState.COMMITTED, t.blocked_reason)
        self.assertIn("a + b", (self.repo / "calc.py").read_text())


if __name__ == "__main__":
    unittest.main()
