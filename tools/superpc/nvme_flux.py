#!/usr/bin/env python3
import argparse
import os
import stat
import time

p = argparse.ArgumentParser(
    description="Read-only sequential storage throughput measurement"
)
p.add_argument("path")
p.add_argument("--mib", type=int, default=128)
p.add_argument("--block-kib", type=int, default=1024)
a = p.parse_args()

if not 1 <= a.mib <= 1024:
    p.error("--mib must be between 1 and 1024")
if not 4 <= a.block_kib <= 4096:
    p.error("--block-kib must be between 4 and 4096")

fd = os.open(a.path, os.O_RDONLY | getattr(os, "O_CLOEXEC", 0))
try:
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode):
        raise SystemExit("Refusing non-regular files and block devices")

    limit = min(info.st_size, a.mib * 1024 * 1024)
    block = a.block_kib * 1024
    offset = 0
    total = 0
    start = time.perf_counter()

    while offset < limit:
        data = os.pread(fd, min(block, limit - offset), offset)
        if not data:
            break
        total += len(data)
        offset += len(data)

    elapsed = time.perf_counter() - start
    rate = total / max(elapsed, 1e-9) / 1024**2

    print("SUPERPC / STORAGE")
    print(f"file        {a.path}")
    print(f"bytes       {total}")
    print(f"seconds     {elapsed:.4f}")
    print(f"throughput  {rate:.2f} MiB/s")
    print("mode        READ-ONLY")
finally:
    os.close(fd)
