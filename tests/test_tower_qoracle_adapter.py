from __future__ import annotations

import json
import os
from pathlib import Path
import sys
import tempfile
import unittest

# llm_kernel is not part of this repository. Where it is missing (CI, other machines) the
# whole module is skipped and says why, instead of failing to collect.
_KERNEL_ROOT = os.environ.get("LLM_KERNEL_ROOT", str(Path.home()))
if _KERNEL_ROOT not in sys.path:
    sys.path.insert(0, _KERNEL_ROOT)
try:
    import llm_kernel  # noqa: F401
except ImportError as missing:
    raise unittest.SkipTest(
        f"llm_kernel not found under {_KERNEL_ROOT} (set LLM_KERNEL_ROOT): {missing}"
    ) from missing

from llm_kernel.contracts import (
    DecisionCode,
    GatePolicy,
    KernelSession,
    KernelState,
)
from llm_kernel.qoracle_bridge import OracleReading
from tower_qoracle_adapter import TowerOracleGateway


class TestTowerOracleGateway(unittest.TestCase):
    def setUp(self) -> None:
        self.t0 = 1_765_785_600
        self.policy = GatePolicy(
            max_skew_sec=30,
            max_session_age_sec=3_600,
            verified_index_ref="idx-prod-v1",
        )
        self.session = KernelSession(
            session_id="ht-qoracle-test",
            session_start_sec=self.t0,
            last_timestamp_sec=self.t0,
        )
        self.tmp_dir = tempfile.TemporaryDirectory()
        self.audit_path = Path(self.tmp_dir.name) / "tower_audit.jsonl"
        self.gateway = TowerOracleGateway(
            session=self.session,
            policy=self.policy,
            audit_path=self.audit_path,
        )

    def tearDown(self) -> None:
        self.tmp_dir.cleanup()

    def test_ingest_commit_deflect_and_rollback_writes_jsonl(self) -> None:
        ok_rec = self.gateway.ingest_reading(
            OracleReading(
                reading_id="ht-1",
                observed_sec=self.t0 + 10,
                summary="Tower oracle verified commit",
                granted_capability="QORACLE_EXEC",
                required_capability="QORACLE_EXEC",
                claim_index_ref="idx-prod-v1",
                evidence_digest="sha256:tower01",
            ),
            server_now_sec=self.t0 + 10,
        )
        self.assertEqual(ok_rec.code, DecisionCode.OK)
        self.assertEqual(ok_rec.to_state, KernelState.COMMITTED)

        bad_rec = self.gateway.ingest_reading(
            OracleReading(
                reading_id="ht-2",
                observed_sec=self.t0 + 20,
                summary="Unverified tower reading",
                granted_capability="QORACLE_EXEC",
                required_capability="QORACLE_EXEC",
                claim_index_ref="idx-old",
                evidence_digest="",
            ),
            server_now_sec=self.t0 + 20,
        )
        self.assertEqual(bad_rec.code, DecisionCode.INDEX_MISMATCH)
        self.assertEqual(bad_rec.to_state, KernelState.DEFLECTED)

        rb_rec = self.gateway.rollback(server_now_sec=self.t0 + 25)
        self.assertEqual(rb_rec.code, DecisionCode.ROLLBACK_APPLIED)
        self.assertEqual(rb_rec.to_state, KernelState.READY)
        self.assertEqual(len(self.session.committed_turns), 1)

        lines = self.audit_path.read_text(encoding="utf-8").strip().splitlines()
        self.assertEqual(len(lines), 3)
        parsed = [json.loads(line) for line in lines]
        self.assertEqual([row["seq"] for row in parsed], [1, 2, 3])

    def test_from_audit_log_resumes_session_and_appends(self) -> None:
        first_rec = self.gateway.ingest_reading(
            OracleReading(
                reading_id="ht-resume-1",
                observed_sec=self.t0 + 15,
                summary="Initial committed reading before restart",
                granted_capability="QORACLE_EXEC",
                required_capability="QORACLE_EXEC",
                claim_index_ref="idx-prod-v1",
                evidence_digest="sha256:resume01",
            ),
            server_now_sec=self.t0 + 15,
        )
        self.assertEqual(first_rec.code, DecisionCode.OK)

        reloaded_gw = TowerOracleGateway.from_audit_log(
            session_id="ht-qoracle-test",
            session_start_sec=self.t0,
            policy=self.policy,
            audit_path=self.audit_path,
        )
        self.assertEqual(reloaded_gw.session.state, KernelState.COMMITTED)
        self.assertEqual(reloaded_gw.session.last_timestamp_sec, self.t0 + 15)
        self.assertEqual(reloaded_gw.session.last_verified_seq, 1)
        self.assertEqual(len(reloaded_gw.session.committed_turns), 1)

        second_rec = reloaded_gw.ingest_reading(
            OracleReading(
                reading_id="ht-resume-2",
                observed_sec=self.t0 + 30,
                summary="Post-restart committed reading",
                granted_capability="QORACLE_EXEC",
                required_capability="QORACLE_EXEC",
                claim_index_ref="idx-prod-v1",
                evidence_digest="sha256:resume02",
            ),
            server_now_sec=self.t0 + 30,
        )
        self.assertEqual(second_rec.seq, 2)
        self.assertEqual(second_rec.code, DecisionCode.OK)
        self.assertEqual(len(reloaded_gw.session.committed_turns), 2)

        lines = self.audit_path.read_text(encoding="utf-8").strip().splitlines()
        self.assertEqual(len(lines), 2)


if __name__ == "__main__":
    unittest.main()
