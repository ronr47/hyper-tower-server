"""Unit, boundary, adversarial, and property tests for inference_admission.py."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))

from inference_admission import (
    AdmissionConfig,
    AdmissionReport,
    evaluate_admission,
    parse_proc_net_tcp,
    verify_receipt,
)

LOOPBACK_18080 = [
    "  0: 0100007F:46A0 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 12345 1 0000000000000000 100 0 0 0 0"
]
WILDCARD_18080 = [
    "  0: 00000000:46A0 00000000:0000 0A 00000000:00000000 00:00000000 00000000 1000 0 12346 1 0000000000000000 100 0 0 0 0"
]
MODELS_OK = {"data": [{"id": "Qwen3-8B-Q4_K_M"}]}
SLOTS_OK = [{"id": 0, "n_ctx": 16384}]
CLEAN_ENV = {"HOME": "/home/ron", "NO_PROXY": "127.0.0.1,localhost"}


class InferenceAdmissionTests(unittest.TestCase):
    def test_happy_path_passes_and_verifies_receipt(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = AdmissionConfig(profile_dir=Path(tmp) / "brave-leo")
            report = evaluate_admission(cfg, LOOPBACK_18080, MODELS_OK, SLOTS_OK, CLEAN_ENV)
            self.assertTrue(report.passed)
            self.assertTrue(verify_receipt(report, cfg.profile_dir, CLEAN_ENV, report.receipt))

    def test_boundary_exact_min_ctx(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = AdmissionConfig(min_ctx=8192, profile_dir=Path(tmp) / "brave-leo")
            report = evaluate_admission(cfg, LOOPBACK_18080, MODELS_OK, [{"n_ctx": 8192}], CLEAN_ENV)
            self.assertTrue(report.passed)
            self.assertEqual(report.effective_ctx, 8192)

    def test_adversarial_wildcard_bind_and_proxy_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cfg = AdmissionConfig(profile_dir=Path(tmp) / "brave-leo")
            dirty_env = dict(CLEAN_ENV, HTTPS_PROXY="http://evil.local:8888")
            report = evaluate_admission(cfg, WILDCARD_18080, MODELS_OK, SLOTS_OK, dirty_env)
            self.assertFalse(report.passed)
            codes = {c.code for c in report.checks if c.status == "FAIL"}
            self.assertIn("LOOPBACK_VIOLATION", codes)
            self.assertIn("PROXY_POLLUTION", codes)

    def test_receipt_detects_model_or_listener_swap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            profile = Path(tmp) / "brave-leo"
            cfg = AdmissionConfig(profile_dir=profile)
            report = evaluate_admission(cfg, LOOPBACK_18080, MODELS_OK, SLOTS_OK, CLEAN_ENV)
            swapped = AdmissionReport(
                passed=report.passed,
                checks=report.checks,
                listener_fingerprint="deadbeef00000000",
                model_id=report.model_id,
                effective_ctx=report.effective_ctx,
                receipt=report.receipt,
            )
            self.assertFalse(verify_receipt(swapped, profile, CLEAN_ENV, report.receipt))

    def test_property_parse_proc_net_tcp_idempotent_filtering(self) -> None:
        combined = LOOPBACK_18080 + WILDCARD_18080
        first = parse_proc_net_tcp(combined, 18080)
        second = parse_proc_net_tcp(combined + LOOPBACK_18080, 18080)
        self.assertEqual(first, second)
        self.assertEqual(len(first), 2)


if __name__ == "__main__":
    unittest.main()
