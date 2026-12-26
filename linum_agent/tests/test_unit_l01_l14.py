"""Integration tests for L01 (intent contract in the engine) and L14 (session export/import over real
engine state). Fixtures only."""

from __future__ import annotations

import json
import os
from unittest import mock

from linum_agent import gates
from linum_agent.checkpoint import build_bundle, restore_bundle
from linum_agent.config import RoleModel, Settings
from linum_agent.engine import SovereignEngine
from linum_agent.intent import IntentValidationError
from linum_agent.models import TaskState
from linum_agent.session import SessionError, export_session, import_session

from .fixtures import write_fake_specsh
from .test_unit import BAD, EngineCase


class IntentEngineTests(EngineCase):
    def test_inferred_scope_contract_and_criteria_reach_agents(self) -> None:
        eng = self.engine()
        t = eng.create_task("fix add", "Make add() in calc.py return a + b.", criteria=["add(2, 3) == 5"])
        self.assertEqual(t.target_paths, ["calc.py"])
        self.assertTrue(t.intent["scope_inferred"])
        self.assertEqual(t.contract_hash, t.intent["contract_hash"])
        created = [e for e in eng.ledger.entries(50) if e["event_type"] == "task_created"][-1]
        self.assertEqual(created["payload"]["contract"]["contract_hash"], t.contract_hash)
        t = eng.run(t.task_id)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        self.assertTrue(all("add(2, 3) == 5" in c["user"] for c in self.fake.calls), "criteria in every prompt")
        self.assertEqual(gates.manifest(t)["contract_hash"], t.contract_hash)

    def test_uncompilable_intent_persists_nothing(self) -> None:
        eng = self.engine()
        for kwargs in ({"title": "x", "prompt": "make it faster"},
                       {"title": "x", "prompt": "edit ../calc.py"},
                       {"title": "x", "prompt": "edit", "scope": [".git/config"]},
                       {"title": "x", "prompt": "edit nothing/here.py"}):
            with self.assertRaises(IntentValidationError, msg=kwargs):
                eng.create_task(**kwargs)
        self.assertEqual(eng.store.list_ids(), [])

    def test_manifest_requires_contract_hash(self) -> None:
        eng = self.engine()
        t = eng.run(eng.create_task("fix add", "fix add", ["calc.py"]).task_id)
        t.contract_hash = ""
        self.assertIn("missing contract_hash", gates.manifest_problems(t))


class SessionEngineTests(EngineCase):
    def second_engine(self, name: str) -> SovereignEngine:
        s = Settings(repo_root=self.repo, state_dir=self.tmp / name, specsh_bin=write_fake_specsh(self.tmp),
                     default_model=RoleModel("llama-cpp", self.fake.endpoint, "fixture-model"),
                     build_cmd="python3 -m py_compile calc.py", test_cmd="python3 -m unittest -q test_calc",
                     max_repair_rounds=1)
        eng = SovereignEngine(s)
        eng.specsh.branch_base = self.tmp / "branches"
        return eng

    def test_export_import_resume_on_another_state_dir(self) -> None:
        eng = self.engine()
        t = eng.run(eng.create_task("fix add", "fix add in calc.py", criteria=["add(2, 3) == 5"]).task_id)
        self.assertEqual(t.state, TaskState.AWAITING_OPERATOR_APPROVAL, t.blocked_reason)
        path = self.tmp / "out" / "s.session.json"
        digest = export_session(build_bundle(eng), path)
        text = path.read_text()
        self.assertNotIn("You are A0", text, "agent system prompts never exported")
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        bundle = import_session(path)
        self.assertEqual(bundle.integrity_hash, digest)
        self.assertTrue(any("awaiting approval" in p for p in bundle.pending_operations))
        self.assertIn(f"{t.task_id}:candidate_manifest_hash", bundle.artifact_hashes)

        other = self.second_engine("state2")
        imported, skipped = restore_bundle(other, bundle)
        self.assertEqual((imported, skipped), ([f"{t.task_id}: INTERRUPTED"], []))
        r = other.store.load(t.task_id)
        self.assertEqual((r.state, r.candidate_hash, r.transaction_id, r.reviews), (TaskState.INTERRUPTED, "", "", []))
        self.assertEqual(r.contract_hash, t.contract_hash)
        self.assertIn("imported from session", r.transitions[-1].reason)
        with self.assertRaises(RuntimeError):
            other.approve(t.task_id, "op", t.candidate_hash)  # imported candidates can never be promoted
        r = other.run(t.task_id)
        self.assertEqual(r.state, TaskState.AWAITING_OPERATOR_APPROVAL, r.blocked_reason)
        self.assertNotEqual(r.transaction_id, t.transaction_id)
        self.assertEqual(restore_bundle(other, bundle)[1], [f"{t.task_id}: already exists locally"])
        self.assertEqual(self.repo_text(), BAD)
        self.assertIn("session_imported", [e["event_type"] for e in other.ledger.entries(500)])

    def test_received_task_imports_as_received(self) -> None:
        eng = self.engine()
        t = eng.create_task("fix add", "fix add", ["calc.py"])
        path = self.tmp / "r.json"
        export_session(build_bundle(eng), path)
        other = self.second_engine("state3")
        self.assertEqual(restore_bundle(other, import_session(path))[0], [f"{t.task_id}: RECEIVED"])

    def test_untrusted_bundle_rejected(self) -> None:
        eng = self.engine()
        eng.create_task("fix add", "fix add", ["calc.py"])
        path = self.tmp / "s.json"
        export_session(build_bundle(eng), path)
        data = json.loads(path.read_text())
        for mutate in (lambda d: d.__setitem__("file_paths", ["../../etc/passwd"]),
                       lambda d: d.__setitem__("verified_results", "not-a-list"),
                       lambda d: d["task_state"]["tasks"][0].__setitem__("task_id", "../x")):
            bad = json.loads(json.dumps(data))
            mutate(bad)
            path.write_text(json.dumps(bad))
            with self.assertRaises(SessionError):
                restore_bundle(eng, import_session(path))


class PromotionFaultTests(EngineCase):
    def test_post_commit_mismatch_restores_verified_baseline(self) -> None:
        eng = self.engine()
        t = eng.run(eng.create_task("fix add", "fix add", ["calc.py"]).task_id)
        with mock.patch.dict(os.environ, {"FAKE_COMMIT_CORRUPT": "1"}):
            t = eng.approve(t.task_id, "op", t.candidate_hash)
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertTrue(t.rollback_verified)
        self.assertIn("baseline restored from verified snapshot", t.transitions[-1].reason)
        self.assertEqual(self.repo_text(), BAD, "repository back to the exact baseline bytes")
        self.assertIn("promotion_restore", [e["event_type"] for e in eng.ledger.entries(500)])

    def test_upper_dir_mismatch_is_failure_not_sandbox_outage(self) -> None:
        eng = self.engine()
        t = eng.run(eng.create_task("fix add", "fix add", ["calc.py"]).task_id)
        with mock.patch.dict(os.environ, {"FAKE_EXEC_EXTRA": "1"}):
            t = eng.approve(t.task_id, "op", t.candidate_hash)
        self.assertEqual(t.state, TaskState.FAILED)
        self.assertIn("promotion failed exit=65", t.transitions[-1].reason)
        self.assertEqual(self.repo_text(), BAD)
        self.assertFalse((self.repo / "unexpected.txt").exists())
