#!/usr/bin/env python3
"""
Integration adapter for AletheiaBandit in sovereign_api.py (127.0.0.1:8420).
Provides cached mmap reads for /dev/shm/aletheia_ring and BANDIT_ENABLED fallback.
"""

from __future__ import annotations

import math
import mmap
import os
from typing import Any, Dict, List, Optional, Tuple

from aletheia_bandit import (
    AletheiaBandit,
    RING_SLOTS,
    SLOT_SIZE,
    SLOT_STRUCT,
    static_480_router,
)

BACKENDS: Dict[str, str] = {
    "npu": "http://127.0.0.1:9932",
    "vulkan": "http://127.0.0.1:18080",
}


class CachedRingReader:
    def __init__(self, shm_path: str = "/dev/shm/aletheia_ring", max_slots: int = 64) -> None:
        self.shm_path = shm_path
        self.max_slots = max_slots
        self._file: Optional[Any] = None
        self._mm: Optional[mmap.mmap] = None
        self._ident: Optional[Tuple[int, int]] = None

    def _ensure_mapped(self) -> Optional[mmap.mmap]:
        expected_min = SLOT_SIZE * RING_SLOTS
        try:
            st = os.stat(self.shm_path)
            if st.st_size < expected_min:
                return None
            ident = (st.st_ino, st.st_size)
            if self._mm is not None and self._ident == ident:
                return self._mm
            self.close()
            f = open(self.shm_path, "rb")
            mm = mmap.mmap(f.fileno(), length=expected_min, access=mmap.ACCESS_READ)
            self._file = f
            self._mm = mm
            self._ident = ident
            return mm
        except OSError:
            self.close()
            return None

    def read_telemetry(self) -> Tuple[float, float, float]:
        mm = self._ensure_mapped()
        if mm is None:
            return 120_000.0, 450_000.0, 0.0

        npu_lat: List[float] = []
        vk_lat: List[float] = []
        inflight = 0
        scanned = 0
        step = max(1, RING_SLOTS // self.max_slots)
        unpack_from = SLOT_STRUCT.unpack_from

        for idx in range(0, RING_SLOTS, step):
            seq, backend_id, flags, latency_us, _, queue_depth, _ = unpack_from(mm, idx * SLOT_SIZE)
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

        def p95(vals: List[float], default_val: float) -> float:
            if not vals:
                return default_val
            s = sorted(vals)
            pos = min(len(s) - 1, int(math.ceil(0.95 * len(s))) - 1)
            return s[max(0, pos)]

        occ = min(1.0, inflight / float(max(1, scanned)))
        return p95(npu_lat, 120_000.0), p95(vk_lat, 450_000.0), occ

    def close(self) -> None:
        if self._mm is not None:
            try:
                self._mm.close()
            except OSError:
                pass
            self._mm = None
        if self._file is not None:
            try:
                self._file.close()
            except OSError:
                pass
            self._file = None
        self._ident = None


class SovereignRouterBridge:
    def __init__(self, shm_path: str = "/dev/shm/aletheia_ring") -> None:
        self.enabled = os.environ.get("BANDIT_ENABLED", "1").strip() not in ("0", "false", "False")
        self.reader = CachedRingReader(shm_path=shm_path)
        self.bandit = AletheiaBandit(shm_path=shm_path)

    def select_backend(
        self,
        prompt_chars: int,
        has_code: bool = False,
        needs_tools: bool = False,
    ) -> Tuple[str, str, Optional[List[float]]]:
        if not self.enabled:
            arm = static_480_router(prompt_chars)
            return arm, BACKENDS[arm], None

        telem = self.reader.read_telemetry()
        arm, feat = self.bandit.select(
            prompt_chars=prompt_chars,
            has_code=has_code,
            needs_tools=needs_tools,
            telemetry_override=telem,
        )
        return arm, BACKENDS[arm], feat

    def record_completion(
        self,
        arm: str,
        feat: Optional[List[float]],
        latency_ms: float,
        error: bool = False,
        schema_valid: bool = True,
        needs_tools: bool = False,
    ) -> Optional[float]:
        if not self.enabled or feat is None:
            return None
        return self.bandit.observe(
            arm=arm,
            x=feat,
            latency_ms=latency_ms,
            error=error,
            schema_valid=schema_valid,
            needs_tools=needs_tools,
        )

# --- Module-level bridge helper for sovereign_api.py ---
_DEFAULT_BRIDGE: Optional[SovereignRouterBridge] = None


def select_arm(
    prompt_chars: int,
    has_code: bool = False,
    needs_tools: bool = False,
) -> Optional[str]:
    global _DEFAULT_BRIDGE
    if _DEFAULT_BRIDGE is None:
        _DEFAULT_BRIDGE = SovereignRouterBridge()
    arm, _, _ = _DEFAULT_BRIDGE.select_backend(
        prompt_chars=prompt_chars,
        has_code=has_code,
        needs_tools=needs_tools,
    )
    return arm
