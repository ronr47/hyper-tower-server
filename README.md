# HTS — Hyper-Tower-Server

A single Linux workstation, treated as a tower of small, sharp tools: telemetry read
straight from shared memory, host hardening that fails closed, a deterministic topology
evolver, and a command (`ht`) that ties them together.

Every tool here is a narrow black box: one job, a plain interface (a CLI, a shared-memory
layout or an HTTP route), and tests that pin its behaviour. Nothing reaches the network
unless you bind it there.

## Layout

| Path | What it is | Build |
|---|---|---|
| `sandboxes/native_metrics` | `telemetry_server`: reads the Vortex packet ring and the `det-topo-evo` snapshot from shared memory; serves `/telemetry`, `/api/topology/{snapshot,health,stream}` | root workspace |
| `sandboxes/native_high_performance` | Data-plane / control-plane experiment with a metrics scraper (`native_scraper`, `native_metrics` bins) | root workspace |
| `sandboxes/volatile_os_engine` | Localhost diskstats probe with I/O timeouts, plus a `bench` bin | root workspace |
| `tools/sovereign/sovereign_shield` | Secret scanner for the tree, plus `host_fortress` (kernel, SSH and `/usr/local/bin` sentinel) | root workspace |
| `det-topo-evo` | Deterministic topology evolution; `--publish` writes a checksummed snapshot to shared memory, with a dashboard “time machine” | standalone |
| `ht-nexus` | `ht`: one command for the workstation tools (`ui`, `build`, `test`, `forge`, `ram`, `beam`) | standalone |
| `ht-qbuild` | Small incremental build runner driven by the `Hyperfile` | standalone |
| `ht-qoracle` | Simulated quantum annealer for Ising problems | standalone |
| `ht-qforge` | ELF inspector with a CPU core probe; never passes control codes to the terminal | standalone |
| `ht-veil` | Guard that opens TCP 22 only after a signed UDP knock | standalone |
| `ht-sentry` | Alerts on new outbound connections | standalone |
| `ht-ops` | Host checks, service files and passphrase-encrypted backups | standalone |
| `ht-linumfs` | Flat, 4 KiB-aligned image of whole files, each checked by FNV-1a 64 | standalone |
| `*.c` at the root | Small C hardware tools (`hud`, `sectormap`, `arenabench`, `elf_raw_map`, `part_elf_vault`) | `cc` |
| `sovereign_audit.sh`, `sovereign_align.sh`, `truth_watch.py` | Repository audit and alignment checks | scripts |

“Standalone” crates carry their own `Cargo.lock` and are built with
`--manifest-path`; they are not members of the root workspace.

## Build and test

```sh
# Root workspace (native_metrics, native_high_performance, volatile_os_engine, sovereign_shield)
cargo test --workspace --locked

# One standalone tool
cargo test --locked --manifest-path ht-qoracle/Cargo.toml

# The Hyperfile graph, built in RAM (run from the repo root; reads ./Hyperfile)
ht-qbuild [node]
```

CI (`.github/workflows/rust.yml`) runs the root workspace and every standalone crate.

## telemetry_server

```sh
telemetry_server [--serve] [--shm] [--bind HOST:PORT]
```

- `--serve` starts the HTTP/JSON endpoint (default `127.0.0.1:9100`).
- `--shm` follows the `/sovereign_vortex_ring_v1` ring instead of a private buffer.
- Unknown arguments, a `--bind` with no value, or one longer than 64 bytes exit with
  status 2 and a usage line — an address is never silently truncated into another one.

Shared memory is always mapped read-only; a slow or vanished writer is skipped after a few
polls, a lapped reader jumps ahead, and a recreated ring is re-attached.

## Conventions

- Build output (`target/`), compiled binaries in `bin/` and private keys in
  `configuration_keys/` are ignored by git. Rebuild binaries; never commit them.
- Every defect fixed gets a regression test next to the code it covers.
- Claims in commits and reports are labelled by what backs them: `DEFINED`, `ASSUMED`,
  `TESTED`, `MEASURED`, `PROVED`.

## Known limits

- Without `--shm`, `telemetry_server` watches a private anonymous mapping that no other
  process can write, so it only ever reports an idle ring. It exists as a self-test.
- `sandboxes/native_high_performance/native_high_performance/` is an older, diverged copy of
  the crate above it and is not built by anything.
- The repository is public: keep secrets out of `configuration_keys/` and everywhere else.
