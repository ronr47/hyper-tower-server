# superpc_stack — arena_pulse telemetry ring

Multi-threaded Q16.16 worker lanes push 64-byte telemetry slots into a
lock-free ring; the main thread drains it concurrently and writes a
4 KiB fsync'd WAL record checked by `verify_wal.py`.

```sh
./ignite.sh [OUT_DIR]   # default OUT_DIR=/tmp/superpc_audit
```

`ignite.sh` builds the executable and `libarena_pulse.so` under
`-std=c11 -O3 -march=native -Wall -Wextra -Werror`, runs one lane per core
for 128 epochs, and verifies the WAL magic and FNV-1a checksum. The program
exits non-zero unless `total == drained + dropped`.

## Design

* `ring_push_slot`: multi-producer; a CAS on `head` reserves a slot, the
  payload is written, then the slot's `generation` is published with release.
* `ring_pop_slot_status`: single consumer; returns `RING_POP_INFLIGHT` when a
  slot is reserved but not yet published, so the drain loop does not mistake
  it for an empty ring.
* A full ring is counted in `dropped_ticks`, never silently ignored.

## Measured (8 cores, 8 lanes x 128 epochs, this host, 2026-12-18)

* 20/20 runs: `total == drained + dropped`, exit 0.
* ThreadSanitizer: 0 reports in 3 runs.
* Drained 256–715 of 1024 per run; the rest is reported as `DROPPED`.

## Known limit

Producers outpace one consumer, so a 256-slot ring drops 30–75% of records
at full load. Zero-loss options: per-lane rings, producer retry with
back-pressure, or a larger ring (reduces but does not remove drops).
