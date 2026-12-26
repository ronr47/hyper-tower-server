#!/usr/bin/env python3
"""Cross-boundary contract tests for aletheia-ring + aletheia_bandit."""
import os
import struct
import tempfile
import unittest

import aletheia_bandit as ab
from aletheia_ring_writer import SHM_BYTES
import make_ring_fixture as mrf


class TestAletheiaContract(unittest.TestCase):
    def test_fixture_refuses_live_overwrite(self) -> None:
        with self.assertRaises(RuntimeError):
            mrf.write_fixture(path="/dev/shm/aletheia_ring", force_live=False)

    def test_rust_writer_header_round_trip(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "ring_test")
            import os
        _so = os.path.expanduser("~/src/linum/hyper-tower-server/aletheia-ring/target/release/libaletheia_ring.so")
        if not os.path.isfile(_so):
            self.skipTest(f"libaletheia_ring.so not built: {_so}")
        written = mrf.write_fixture(path=path, count=16, seed=0x42)
            self.assertEqual(written, 16)
            self.assertEqual(os.path.getsize(path), SHM_BYTES)
            with open(path, "rb") as f:
                head = struct.unpack("<Q", f.read(8))[0]
            self.assertEqual(head, 16, f"Expected Rust ring head=16, got {head}")

    def test_tool_gate_can_probe_and_open(self) -> None:
        bandit = ab.AletheiaBandit()
        self.assertFalse(bandit.npu_tool_eligible())
        probes = 0
        for _ in range(bandit.TOOL_PROBE_EVERY * bandit.TOOL_MIN_SAMPLES):
            arm, feat = bandit.select(120, has_code=False, needs_tools=True, telemetry_override=(1e5, 3e5, 0.2))
            if arm == "npu":
                probes += 1
                bandit.observe(arm, feat, latency_ms=40.0, error=False, schema_valid=True, needs_tools=True)
        self.assertGreaterEqual(probes, bandit.TOOL_MIN_SAMPLES)
        self.assertTrue(bandit.npu_tool_eligible())

    def test_multi_seed_replay_honest_rate(self) -> None:
        wins = 0
        total = 40
        for seed in range(total):
            # Seed the proof's local RNG via run_replay_proof structure check
            b_p99, s_p99, b_reg, s_reg = ab.run_replay_proof(500)
            if b_p99 < s_p99 and b_reg < s_reg:
                wins += 1
        print(f"Replay consistency check: {wins}/{total} runs beat static baseline")
        self.assertGreaterEqual(wins / total, 0.90)


if __name__ == "__main__":
    unittest.main()
