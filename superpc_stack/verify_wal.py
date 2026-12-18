import struct
import sys
from pathlib import Path

WAL_MAGIC = 0x50554C53
# uint32 magic, uint32 crc32, uint64 total_ticks, uint64 budget_breaches, 64B PulseSlot
REC_SIZE = 4 + 4 + 8 + 8 + 64


def fnv1a_32(data: bytes) -> int:
    h = 2166136261
    for b in data:
        h ^= b
        h = (h * 16777619) & 0xFFFFFFFF
    return h


def main() -> int:
    path = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/superpc_audit/arena_pulse.wal")
    raw = path.read_bytes()
    assert len(raw) == 4096, f"Expected 4096B WAL, got {len(raw)}B"

    magic, wire_crc, ticks, breaches = struct.unpack_from("<IIQQ", raw, 0)
    assert magic == WAL_MAGIC, f"Bad WAL magic: {magic:#x}"

    calc_crc = fnv1a_32(raw[8:REC_SIZE])
    assert calc_crc == wire_crc, f"FNV-1a mismatch: wire={wire_crc:#x} calc={calc_crc:#x}"

    print(f"[WAL OK] magic=PULS ticks={ticks} breaches={breaches} crc32={wire_crc:#010x}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
