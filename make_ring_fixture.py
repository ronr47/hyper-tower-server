#!/usr/bin/env python3
"""Write test telemetry frames through the real Rust AletheiaWriter ABI."""
import argparse
import os
import random
from aletheia_ctx import BackendId
from aletheia_ring_writer import AletheiaWriter, SHM_BYTES, SHM_PATH

DEFAULT_TEST_PATH = "/tmp/aletheia_ring_test"

def write_fixture(path: str = DEFAULT_TEST_PATH, count: int = 128, seed: int = 0x42, force_live: bool = False) -> int:
    if os.path.abspath(path) == os.path.abspath(SHM_PATH) and not force_live:
        raise RuntimeError(f"Refusing to overwrite live {SHM_PATH}; pass --force-live to override.")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.truncate(SHM_BYTES)
        f.seek(0)
        f.write(b"\x00" * 128)
    rng = random.Random(seed)
    w = AletheiaWriter(shm_path=path)
    try:
        for i in range(count):
            is_npu = (i % 2) == 0
            bid = int(BackendId.OPENVINO_QWEN25_1_5B if is_npu else BackendId.VULKAN_QWEN3_8B)
            lat_us = rng.randint(35_000, 140_000) if is_npu else rng.randint(180_000, 950_000)
            w.record(lat_us, bid, 0)
    finally:
        w.close()
    return count

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--path", default=DEFAULT_TEST_PATH)
    p.add_argument("--count", type=int, default=128)
    p.add_argument("--force-live", action="store_true")
    args = p.parse_args()
    n = write_fixture(path=args.path, count=args.count, force_live=args.force_live)
    print(f"Wrote {n} real Rust SlotFrames to {args.path}")
