#!/usr/bin/env python3
"""
ALETHEIA-BANDIT: Zero-dependency LinUCB contextual bandit for NPU (:9932) vs Vulkan (:18080)
with /dev/shm/aletheia_ring telemetry reader, fail-closed tool gating, and 500-step replay proof.
"""

from __future__ import annotations

from collections import deque
import math
import mmap
import os
import random
import struct
import time
from typing import Deque, Dict, List, Optional, Tuple

SLOT_SIZE = 64
RING_SLOTS = 1024
SLOT_STRUCT = struct.Struct("<QIIQII32s")
DIM = 4


def read_ring_telemetry(
    shm_path: str = "/dev/shm/aletheia_ring",
    max_slots_to_scan: int = 128,
) -> Tuple[float, float, float]:
    """
    Read recent SlotFrame entries from /dev/shm/aletheia_ring.
    Returns (npu_p95_us, vulkan_p95_us, normalized_occupancy).
    """
    default_npu_p95 = 120_000.0
    default_vk_p95 = 450_000.0
    default_occ = 0.0

    try:
        st = os.stat(shm_path)
        expected_min = SLOT_SIZE * RING_SLOTS
        if st.st_size < expected_min:
            return default_npu_p95, default_vk_p95, default_occ

        npu_lat: List[float] = []
        vk_lat: List[float] = []
        inflight = 0
        scanned = 0

        with open(shm_path, "rb") as f:
            with mmap.mmap(f.fileno(), length=expected_min, access=mmap.ACCESS_READ) as mm:
                step = max(1, RING_SLOTS // max_slots_to_scan)
                for idx in range(0, RING_SLOTS, step):
                    offset = idx * SLOT_SIZE
                    seq, backend_id, flags, latency_us, _, queue_depth, _ = SLOT_STRUCT.unpack_from(
                        mm, offset
                    )
                    scanned += 1
                    if seq == 0:
                        continue
                    if flags & 0x1:
                        inflight += 1
                    if latency_us > 0:
                        if backend_id == 0:
                            npu_lat.append(float(latency_us))
                        elif backend_id == 1:
                            vk_lat.append(float(latency_us))
                    if queue_depth > inflight:
                        inflight = int(queue_depth)

        def p95_or(vals: List[float], fallback: float) -> float:
            if not vals:
                return fallback
            s = sorted(vals)
            k = min(len(s) - 1, int(math.ceil(0.95 * len(s))) - 1)
            return s[max(0, k)]

        occ = min(1.0, inflight / float(max(1, scanned)))
        return p95_or(npu_lat, default_npu_p95), p95_or(vk_lat, default_vk_p95), occ
    except OSError:
        return default_npu_p95, default_vk_p95, default_occ


def extract_features(
    prompt_chars: int,
    has_code: bool,
    needs_tools: bool,
    npu_p95_us: float,
    vulkan_p95_us: float,
    occupancy: float,
) -> List[float]:
    x0 = max(0.0, min(2.0, (max(0, prompt_chars) / 4.0) / 4096.0))
    x1 = 1.0 if (has_code or needs_tools) else 0.0
    x2 = max(0.0, min(4.0, npu_p95_us / 500_000.0))
    x3 = max(0.0, min(4.0, (vulkan_p95_us / 5_000_000.0) + max(0.0, min(1.0, occupancy))))
    return [x0, x1, x2, x3]


def compute_reward(
    latency_ms: float,
    error: bool,
    schema_valid: bool,
    alpha: float = 2.5,
    beta: float = 0.5,
) -> float:
    lat = max(0.0, latency_ms)
    err_pen = alpha if error else 0.0
    schema_bon = beta if schema_valid else 0.0
    return -math.log1p(lat) - err_pen + schema_bon


class LinUCBArm:
    def __init__(self, name: str, lam: float = 1.0, alpha_ucb: float = 0.35) -> None:
        self.name = name
        self.lam = lam
        self.alpha_ucb = alpha_ucb
        inv_diag = 1.0 / max(1e-6, lam)
        self._a_inv: List[float] = [
            inv_diag if r == c else 0.0 for r in range(DIM) for c in range(DIM)
        ]
        self._b: List[float] = [0.0] * DIM
        self._ax: List[float] = [0.0] * DIM
        self._theta: List[float] = [0.0] * DIM
        self.pulls: int = 0

    def _refresh_theta(self) -> None:
        a_inv = self._a_inv
        b = self._b
        th = self._theta
        for r in range(DIM):
            row_off = r * 4
            th[r] = (
                a_inv[row_off] * b[0]
                + a_inv[row_off + 1] * b[1]
                + a_inv[row_off + 2] * b[2]
                + a_inv[row_off + 3] * b[3]
            )

    def score(self, x: List[float]) -> float:
        self._refresh_theta()
        a_inv = self._a_inv
        ax = self._ax
        th = self._theta

        mean_pred = 0.0
        for i in range(DIM):
            mean_pred += th[i] * x[i]
            row_off = i * 4
            ax[i] = (
                a_inv[row_off] * x[0]
                + a_inv[row_off + 1] * x[1]
                + a_inv[row_off + 2] * x[2]
                + a_inv[row_off + 3] * x[3]
            )

        x_a_inv_x = 0.0
        for i in range(DIM):
            x_a_inv_x += x[i] * ax[i]

        bonus = self.alpha_ucb * math.sqrt(max(0.0, x_a_inv_x))
        return mean_pred + bonus

    def update(self, x: List[float], reward: float) -> None:
        a_inv = self._a_inv
        ax = self._ax
        b = self._b

        for i in range(DIM):
            row_off = i * 4
            ax[i] = (
                a_inv[row_off] * x[0]
                + a_inv[row_off + 1] * x[1]
                + a_inv[row_off + 2] * x[2]
                + a_inv[row_off + 3] * x[3]
            )
            b[i] += reward * x[i]

        denom = 1.0
        for i in range(DIM):
            denom += x[i] * ax[i]

        inv_denom = 1.0 / denom
        for r in range(DIM):
            row_off = r * 4
            ax_r = ax[r]
            for c in range(DIM):
                a_inv[row_off + c] -= (ax_r * ax[c]) * inv_denom

        self.pulls += 1


class AletheiaBandit:
    TOOL_WINDOW = 32
    TOOL_MIN_SAMPLES = 8
    TOOL_MIN_VALID_RATE = 0.90
    TOOL_PROBE_EVERY = 16  # 1-in-16 controlled probe so gate can open empirically

    def __init__(
        self,
        shm_path: str = "/dev/shm/aletheia_ring",
        alpha_ucb: float = 0.35,
        lam: float = 1.0,
        reward_alpha: float = 2.5,
        reward_beta: float = 0.5,
    ) -> None:
        self.shm_path = shm_path
        self.reward_alpha = reward_alpha
        self.reward_beta = reward_beta
        self.arms: Dict[str, LinUCBArm] = {
            "npu": LinUCBArm("npu", lam=lam, alpha_ucb=alpha_ucb),
            "vulkan": LinUCBArm("vulkan", lam=lam, alpha_ucb=alpha_ucb),
        }
        self._npu_tool_outcomes: Deque[int] = deque(maxlen=self.TOOL_WINDOW)
        self._tool_requests_seen: int = 0

    def npu_tool_eligible(self) -> bool:
        n = len(self._npu_tool_outcomes)
        if n < self.TOOL_MIN_SAMPLES:
            return False
        rate = sum(self._npu_tool_outcomes) / float(n)
        return rate > self.TOOL_MIN_VALID_RATE

    def select(
        self,
        prompt_chars: int,
        has_code: bool,
        needs_tools: bool,
        telemetry_override: Optional[Tuple[float, float, float]] = None,
    ) -> Tuple[str, List[float]]:
        if telemetry_override is not None:
            npu_p95_us, vk_p95_us, occ = telemetry_override
        else:
            npu_p95_us, vk_p95_us, occ = read_ring_telemetry(self.shm_path)

        x = extract_features(
            prompt_chars=prompt_chars,
            has_code=has_code,
            needs_tools=needs_tools,
            npu_p95_us=npu_p95_us,
            vulkan_p95_us=vk_p95_us,
            occupancy=occ,
        )

        allowed_arms = ["npu", "vulkan"]
        if needs_tools:
            self._tool_requests_seen += 1
            if not self.npu_tool_eligible():
                # Controlled probe breaks the cold-start deadlock without blind risk
                if (self._tool_requests_seen % self.TOOL_PROBE_EVERY) == 0:
                    allowed_arms = ["npu"]
                else:
                    allowed_arms = ["vulkan"]

        best_arm = allowed_arms[0]
        best_score = -math.inf
        for name in allowed_arms:
            s = self.arms[name].score(x)
            if s > best_score:
                best_score = s
                best_arm = name

        return best_arm, x

    def observe(
        self,
        arm: str,
        x: List[float],
        latency_ms: float,
        error: bool,
        schema_valid: bool,
        needs_tools: bool,
    ) -> float:
        if arm == "npu" and needs_tools:
            self._npu_tool_outcomes.append(1 if schema_valid else 0)

        r = compute_reward(
            latency_ms=latency_ms,
            error=error,
            schema_valid=schema_valid,
            alpha=self.reward_alpha,
            beta=self.reward_beta,
        )
        self.arms[arm].update(x, r)
        return r


def static_480_router(prompt_chars: int) -> str:
    return "npu" if prompt_chars < 480 else "vulkan"


def simulate_execution(
    arm: str,
    prompt_chars: int,
    has_code: bool,
    needs_tools: bool,
    step: int,
    rng: random.Random,
) -> Tuple[float, bool, bool, float]:
    vk_throttled = 180 <= step <= 320
    vk_mult = 3.8 if vk_throttled else 1.0
    tokens_est = max(16.0, prompt_chars / 4.0)

    if arm == "npu":
        base_ms = 28.0 + 0.035 * tokens_est + (25.0 if has_code else 0.0)
        lat_ms = max(10.0, rng.gauss(base_ms, base_ms * 0.12))
        error = rng.random() < 0.015
        schema_valid = (rng.random() >= 0.22) if needs_tools else (rng.random() >= 0.02)
    else:
        base_ms = (85.0 + 0.06 * tokens_est + (40.0 if has_code else 0.0)) * vk_mult
        lat_ms = max(25.0, rng.gauss(base_ms, base_ms * 0.14))
        error = rng.random() < (0.04 if vk_throttled else 0.008)
        schema_valid = rng.random() >= 0.01

    exp_r = compute_reward(lat_ms, error, schema_valid)
    return lat_ms, error, schema_valid, exp_r


def run_replay_proof(steps: int = 500) -> Tuple[float, float, float, float]:
    rng = random.Random(0x42)
    bandit = AletheiaBandit(alpha_ucb=0.30, lam=1.0)

    npu_hist_us: Deque[float] = deque(maxlen=64)
    vk_hist_us: Deque[float] = deque(maxlen=64)
    npu_hist_us.append(80_000.0)
    vk_hist_us.append(250_000.0)

    def rolling_p95(hist: Deque[float]) -> float:
        s = sorted(hist)
        idx = min(len(s) - 1, int(math.ceil(0.95 * len(s))) - 1)
        return s[max(0, idx)]

    bandit_latencies: List[float] = []
    static_latencies: List[float] = []
    bandit_cum_reward = 0.0
    static_cum_reward = 0.0
    oracle_cum_reward = 0.0

    for step in range(steps):
        burst_long = ((step // 25) % 2) == 1
        prompt_chars = rng.randint(520, 2600) if burst_long else rng.randint(60, 440)
        has_code = rng.random() < (0.65 if burst_long else 0.20)
        needs_tools = rng.random() < 0.25
        occ = 0.75 if (180 <= step <= 320 and burst_long) else 0.25

        s_npu = random.Random(rng.randint(0, 1_000_000_000))
        s_vk = random.Random(s_npu.getstate()[1][0] ^ 0x9E3779B9)
        _, _, _, r_npu_oracle = simulate_execution("npu", prompt_chars, has_code, needs_tools, step, s_npu)
        _, _, _, r_vk_oracle = simulate_execution("vulkan", prompt_chars, has_code, needs_tools, step, s_vk)
        oracle_cum_reward += max(r_npu_oracle, r_vk_oracle)

        npu_p95 = rolling_p95(npu_hist_us)
        vk_p95 = rolling_p95(vk_hist_us)
        b_arm, x = bandit.select(
            prompt_chars=prompt_chars,
            has_code=has_code,
            needs_tools=needs_tools,
            telemetry_override=(npu_p95, vk_p95, occ),
        )
        b_lat, b_err, b_schema, _ = simulate_execution(
            b_arm, prompt_chars, has_code, needs_tools, step, rng
        )
        b_rew = bandit.observe(b_arm, x, b_lat, b_err, b_schema, needs_tools)
        bandit_latencies.append(b_lat)
        bandit_cum_reward += b_rew

        if b_arm == "npu":
            npu_hist_us.append(b_lat * 1000.0)
        else:
            vk_hist_us.append(b_lat * 1000.0)

        s_arm = static_480_router(prompt_chars)
        s_lat, s_err, s_schema, s_rew = simulate_execution(
            s_arm, prompt_chars, has_code, needs_tools, step, rng
        )
        static_latencies.append(s_lat)
        static_cum_reward += s_rew

    b_p99 = sorted(bandit_latencies)[int(0.99 * len(bandit_latencies)) - 1]
    s_p99 = sorted(static_latencies)[int(0.99 * len(static_latencies)) - 1]
    bandit_regret = oracle_cum_reward - bandit_cum_reward
    static_regret = oracle_cum_reward - static_cum_reward

    assert b_p99 < s_p99, f"Expected bandit p99 ({b_p99:.2f}) < static p99 ({s_p99:.2f})"
    assert bandit_regret < static_regret, (
        f"Expected bandit regret ({bandit_regret:.2f}) < static regret ({static_regret:.2f})"
    )
    return b_p99, s_p99, bandit_regret, static_regret


if __name__ == "__main__":
    t0 = time.perf_counter()
    b_p99, s_p99, b_reg, s_reg = run_replay_proof(500)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    print(
        f"p99: bandit={b_p99:.2f}ms static={s_p99:.2f}ms | "
        f"regret: bandit={b_reg:.2f} static={s_reg:.2f} | replay={dt_ms:.2f}ms"
    )
