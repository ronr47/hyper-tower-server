#!/usr/bin/env python3
"""
Populate /dev/shm/aletheia_ring (65536 bytes: 1024 x 64B SlotFrame) for local testing.
"""

import os
import random
from aletheia_bandit import RING_SLOTS, SLOT_SIZE, SLOT_STRUCT

SHM_PATH = "/dev/shm/aletheia_ring"


def write_fixture(path: str = SHM_PATH, seed: int = 0x42) -> int:
    rng = random.Random(seed)
    buf = bytearray(SLOT_SIZE * RING_SLOTS)

    for idx in range(RING_SLOTS):
        seq = idx + 1
        backend_id = idx % 2  # 0 = npu (:9932), 1 = vulkan (:18080)
        flags = 0x1 if (idx % 32 == 0) else 0x0
        if backend_id == 0:
            latency_us = rng.randint(35_000, 140_000)
        else:
            latency_us = rng.randint(180_000, 950_000)
        prompt_tokens = rng.randint(32, 2048)
        queue_depth = 1 if (idx % 64 == 0) else 0
        reserved = b"\x00" * 32

        SLOT_STRUCT.pack_into(
            buf,
            idx * SLOT_SIZE,
            seq,
            backend_id,
            flags,
            latency_us,
            prompt_tokens,
            queue_depth,
            reserved,
        )

    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(buf)
    return len(buf)


if __name__ == "__main__":
    written = write_fixture()
    print(f"Wrote {written} bytes to {SHM_PATH}")
