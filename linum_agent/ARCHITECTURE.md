# Linum Sovereign Code: runtime architecture and layer status

This document tracks the rearchitecture directive's layers L00–L14 against the code that exists now.

Status labels:
- **IMPLEMENTED**: the code exists.
- **TESTED**: fixture unit tests pass.
- **LIVE**: exercised against real llama-server and specsh.
- **PARTIAL**: some of the contract exists.
- **NOT STARTED**: nothing yet.

Verified substrate (2026-12-24, observed and not assumed):
- **llama-server:** the `build-vulkan` binary (b13190-e43fe3ba5), loopback port 18080, model `/opt/models/Qwen3-8B-Q4_K_M.gguf` with alias `qwen3-8b`.
  - Flags: `-c 16384 -np 1 --n-gpu-layers 99 --flash-attn on --jinja`, thinking disabled.
  - `/props` and `/slots` both report n_ctx 16384 with 1 slot. `/v1/models` reports n_ctx_train 40960.
- **Token counting:** `/apply-template` followed by `/tokenize` matches the server's own `usage.prompt_tokens` (36 = 36).
- **Streaming:** each SSE chunk repeats `model`, and the final chunk carries `usage` and `timings`.
- **specsh** at `~/.cargo/bin/specsh` (sha256 799e44f8…) provides `--exec/--commit/--discard/--snapshot/--restore`.
  - `--exec` leaves the target untouched and records changes in `/tmp/specsh/<branch>/upper`.
  - The user namespace is allowed by the AppArmor profile `/etc/apparmor.d/specsh`.

## Layer matrix

| Layer | Module(s) | Interface | Failure semantics | Bounds | Status |
|---|---|---|---|---|---|
| L00 Terminal interaction | cli.py, cockpit.py | `linum-agent <cmd>`; curses cockpit | Errors are shown in the status line and exit codes are non-zero | Telemetry refreshes about every 2 s | IMPLEMENTED (cockpit has no automated test) |
| L01 Operator intent compiler | none | | | | NOT STARTED: the task is title, prompt and explicit scope |
| L02 Persistent task scheduler | fsm.py, engine.py, scheduler.py | `StateStore`, `claim/release`, `InferenceGate` | Atomic saves; a crashed owner is detected through flock and marked INTERRUPTED | Queue of 16 with a 900 s wait | TESTED, LIVE |
| L03 Semantic repository index | policy.py, deps.py, tools.py | `iter_repo_files`, `search_source`, `inspect_symbol`, `inspect_dependencies` | Denied paths raise ScopeViolation; manifest parse errors are reported | Depth 24, 400/5000 files, 512 KiB per file, 200 search hits | PARTIAL: bounded lexical discovery only, no semantic index |
| L04 Context and token budget | budget.py, agents.py | `fit(requested, prompt_tokens, ctx)` | CONTEXT_OVERFLOW fails closed; an unverified count is recorded as unverified | 64-token margin, at least 64 completion tokens | TESTED, LIVE |
| L05 Inference adapter | localhttp.py, inference.py | `probe_server`, `count_prompt_tokens`, `complete(..., cancel, on_delta)` | REDIRECT_REJECTED, DEADLINE_EXCEEDED, CANCELLED, MODEL_SUBSTITUTED, MALFORMED_RESPONSE, RESPONSE_TOO_LARGE | Total deadline per request, 4 MiB body, 256 KiB line | TESTED, LIVE |
| L06 Six-agent kernel | agents.py, prompts.py, pipeline.py | `Agent.ask` | Per-agent call and token budgets; every request is a separate inference pass, and a shared model is disclosed in the ledger | Per-role budgets | TESTED, LIVE |
| L07 Typed tool dispatcher | tools.py, deps.py | `ToolDispatcher.dispatch(name, args)` | invalid_tool_args, unauthorized_path, secret_content, sandbox_unavailable | Schema rejects unknown or extra arguments; commands come from the operator only | TESTED, LIVE |
| L08 Speculative execution | specsh.py (+ specsh `--exec`) | `Specsh.exec/commit/discard` | Sandbox setup failure gives BLOCKED; there is never a host fallback | exec timeout 900 s; the process group is killed on timeout | TESTED, LIVE |
| L09 Snapshot and transactions | txn.py, engine.py | `baseline`, `snapshot_and_verify`, `stage`, `read_staged`, `promote`, `rollback` | SHA-256 is verified after restore into scratch; a restore never targets the repo | | TESTED, LIVE |
| L10 Compile and verify | tools.py, pipeline.py | `compile`, `run_tests`, `run_benchmark` inside the sandbox | A non-zero exit triggers a repair round; timeout or a missing command gives BLOCKED | | TESTED, LIVE |
| L11 Adversarial tribunal | tribunal.py, review.py, gates.py | `review`, `assess`, `candidate_findings` | Deterministic gates run before votes and cannot be overridden; VETO, BLOCK or malformed replies fail the round | 5 non-author reviews | TESTED, LIVE |
| L12 Approval and promotion | engine.py, gates.py | `approve(task, operator, candidate_hash)` | The baseline, staged bytes, gates and manifest hash are re-checked before promotion | | TESTED, LIVE |
| L13 Audit ledger | ledger.py | `append`, `verify` | Chained SHA-256; tampering is detected; secrets are redacted | 4000-character fields | TESTED, LIVE |
| L14 Session restoration | none | | | | NOT STARTED: task state persists, but there is no export, import or provider migration |

## Transaction protocol mapping

| Directive step | FSM state(s) | Evidence bound |
|---|---|---|
| DISCOVER | DISCOVERING | Scope baseline SHA-256 plus git HEAD gives `baseline_hash`; `transaction_id`; `tool_permissions` |
| PLAN | PLANNING | A01 plan stored in `artifacts.plan` |
| ADMIT | ADMISSION | Fresh live VXNQR admission, recorded as an unbound snapshot receipt |
| IMPLEMENT | IMPLEMENTING | A02 files go through `propose_patch` with the expected base SHA-256, then the deterministic gates; gives `candidate_hash` |
| SNAPSHOT_BASELINE | SNAPSHOT_VERIFICATION | HTLFS image of the original scope, restored into scratch and SHA-256 verified; gives `snapshot_hash`. The repo is never mutated before promotion, so the baseline is captured before any mutation. |
| INSPECT_DIFF | REVIEWING (first step) | The `inspect_diff` output is given to the reviewers |
| BUILD / TEST | BUILDING / TESTING | `build_evidence` and `test_evidence`: exit code, output SHA-256, command, candidate_hash |
| REVIEW | REVIEWING | 5 review receipts, each bound to task, baseline and candidate |
| ASSESS | ASSESSING | A06 verdict bound to candidate_hash |
| APPROVAL | AWAITING_OPERATOR_APPROVAL | `candidate_manifest_hash` covers all of the above |
| COMMIT / ROLLBACK | COMMITTED / ROLLED_BACK | `specsh --commit` plus a post-promotion SHA-256 check / verified `--discard` with the scope unchanged |

A changed candidate clears its reviews, build and test evidence, and manifest hash.

## Known limitations, ranked

1. **Partially applied commit.** If the hash check after promotion fails, the repository has already been changed and the task becomes FAILED. Nothing automatically restores the verified baseline files over the changed scope yet.
2. **Missing layers.** L01, L14 and the semantic part of L03 are not started.
3. **Cockpit.** It still uses the older 10-pane layout, not the F1–F8 layout from the directive. It shows the live per-agent streams buffered by the engine (`engine.streams`), but has no syntax highlighting.
4. **Ollama.** It uses a non-streaming request. It is still bounded by the total deadline and cancellation, but it has no live deltas or pre-count.
5. **Module size.** `pipeline.py` (220 lines) and `tools.py` (209 lines) are over the 200-line target.
