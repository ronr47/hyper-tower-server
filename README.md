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
| `ht-nexus` | `ht`: one command for the workstation tools (`ui`, `build`, `test`, `forge`, `ram`, `beam`, `ai`) | standalone |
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

## ht ai — a local model, loopback only

```sh
ht ai serve                                  # llama-server, Vulkan, all layers on the GPU, 127.0.0.1:18080
ht ai doctor                                 # server identity, loaded model, GPU offload (from /proc)
ht ai "explain this error"                   # answer on stdout
cat notes.md | ht ai summarize in 3 lines    # piped text is appended to the prompt
ht ai --json --seed 7 "classify: $line"      # one line of JSON, errors included
ht ai --backend ollama -m qwen3:8b "hi"      # ollama on 127.0.0.1:11434
ht ai bench --model /path/model.gguf         # CPU vs GPU numbers for one model
```

- **Never leaves the machine.** `--host` (or `HT_AI_HOST`) must be a literal loopback
  `ip:port` — `127.0.0.0/8` or `[::1]`. Names such as `localhost` are refused because they
  go through `/etc/hosts` and the resolver; the connected peer is checked again after
  connecting. A refused host exits 2 before any socket is opened.
- **Deterministic by default.** Temperature 0, seed 42, `stream:false`, Qwen3 thinking off
  (`--think` turns it on). The same model, llama.cpp build and device give the same answer;
  GPU kernels and batch sizes are not guaranteed bit-identical across builds or devices.
- **No silent fallback.** If the chosen backend is down, the command fails and says how to
  start it or pick another; it never answers from a different model than the one asked.
- **Exit codes:** 0 ok · 1 backend failed, timed out or is unhealthy · 2 usage or configuration.
- **Settings:** flags win over `HT_AI_BACKEND`, `HT_AI_HOST`, `HT_AI_MODEL`; `serve` uses
  `HT_LLAMA_SERVER`, else `~/src/ai/llama.cpp/build-vulkan/bin/llama-server`, else
  `llama-server` on `PATH`.
- **Port 18080**, not llama-server's default 8080: on this workstation 8080 and 8081 are held
  by other programs. `doctor` tells llama-server from whatever else answers on a port.

### Benchmark (Intel Arc 130V/140V, Lunar Lake, Vulkan)

Measured 2026-12-16, llama.cpp build 13190 (`e43fe3ba5`), 31 GiB RAM, on mains power. Two
full runs; where they differ by more than 5 % both are shown (first / idle re-run).

| Model (Q4_K_M) | Device | Prompt tok/s (pp512) | Generate tok/s (tg128) | RSS MiB | GPU MiB |
|---|---|---:|---:|---:|---:|
| qwen2.5-coder 0.5B instruct | CPU | 199 / 197 | 61.5 / 60.5 | 579 | 0 |
| qwen2.5-coder 0.5B instruct | Vulkan | 6437 / 6405 | 159 / 153 | 148 | 872 |
| qwen2.5-coder 7B (`qwen2.5-coder-16k.gguf`) | CPU | 17.1 / 17.0 | 6.5 / 6.3 | 7742 | 0 |
| qwen2.5-coder 7B (`qwen2.5-coder-16k.gguf`) | Vulkan | 581 / 460 | 19.5 / 17.1 | 148 | 4908 |
| Qwen3 8B | CPU | 15.3 / 15.1 | 6.0 / 5.9 | 8268 | 0 |
| Qwen3 8B | Vulkan | 502 / 444 | 16.9 / 17.3 | 148–162 | 5280 |

Reproduce with `ht-nexus/bench/llm_bench.sh model.gguf ...` (llama-bench, 3 repetitions;
CPU runs use `-dev none` so nothing is offloaded). `gpu MiB` is the process's
`drm-total-*` memory from `/proc/PID/fdinfo`; on this integrated GPU it is shared system
RAM, which is why `rss` falls when the model moves to the GPU.

**What this settles.** The GPU is not optional: on every model it is 27–34× faster at reading
a prompt and 2.5–3× faster at writing, and it moves the weights out of process RSS.
`ht ai serve` therefore always passes `-ngl 99`, and runs the Vulkan build, because the
packaged `/usr/bin/llama-server` sees no GPU at all.

**Default model: `/opt/models/Qwen3-8B-Q4_K_M.gguf`** (`RECOMMENDED_MODEL` in `src/ai.rs`):
about 17 tok/s generation — a 200-token answer in roughly 12 s — and 6.1 GiB of GPU memory
once llama-server adds an 8192-token context (as `ht ai doctor` reports it). The 7B coder is
no faster in practice (the two runs overlap) and is the better pick only for code; the 0.5B
model is 9× faster and suits short, mechanical tasks. The 300 s default `--timeout` covers a
full 1024-token answer (~60 s) plus an 8192-token prompt (~18 s) with margin.

Live check against `ht ai serve` with Qwen3 8B: `doctor` reported HEALTHY with `-ngl 99` and
6136 MiB on the GPU; a 42-token piped prompt answered in 1.7 s at 17.5 tok/s; the same prompt
with the same seed gave the same answer twice.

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
