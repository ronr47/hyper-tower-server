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
| L00 Terminal interaction | cli.py, cockpit.py, panes.py | `linum-agent <cmd>`; curses cockpit with panes F1–F8; `cockpit --headless` | Errors are shown in the status line and exit codes are non-zero; values not available show as UNKNOWN | Telemetry refreshes about every 2 s; layouts down to 40 columns | TESTED (fake screen); smoke-tested in a real pty at 100x30 and 50x20 |
| L01 Operator intent compiler | intent.py (operator-authored, reviewed), engine.py | `compile_intent(...) -> IntentContract`; `create_task` | IntentValidationError, and nothing is persisted. Traversal, URLs, restricted or denied paths and an empty scope are rejected. An inferred scope must exist in the repo. | Title up to 120 characters, prompt up to 8000, repairs 0–5, optional token cap 16–4096 | TESTED |
| L02 Persistent task scheduler | fsm.py, engine.py, scheduler.py | `StateStore`, `claim/release`, `InferenceGate` | Atomic saves; a crashed owner is detected through flock and marked INTERRUPTED | Queue of 16 with a 900 s wait | TESTED, LIVE |
| L03 Semantic repository index | policy.py, deps.py, tools.py | `iter_repo_files`, `search_source`, `inspect_symbol`, `inspect_dependencies` | Denied paths raise ScopeViolation; manifest parse errors are reported | Depth 24, 400/5000 files, 512 KiB per file, 200 search hits | PARTIAL: bounded lexical discovery only, no semantic index |
| L04 Context and token budget | budget.py, agents.py | `fit(requested, prompt_tokens, ctx)` | CONTEXT_OVERFLOW fails closed; an unverified count is recorded as unverified | 64-token margin, at least 64 completion tokens | TESTED, LIVE |
| L05 Inference adapter | localhttp.py, inference.py | `probe_server`, `count_prompt_tokens`, `complete(..., cancel, on_delta)` | REDIRECT_REJECTED, DEADLINE_EXCEEDED, CANCELLED, MODEL_SUBSTITUTED, MALFORMED_RESPONSE, RESPONSE_TOO_LARGE | Total deadline per request, 4 MiB body, 256 KiB line | TESTED, LIVE |
| L06 Six-agent kernel | agents.py, prompts.py, pipeline.py | `Agent.ask` | Per-agent call and token budgets; every request is a separate inference pass, and a shared model is disclosed in the ledger | Per-role budgets | TESTED, LIVE |
| L07 Typed tool dispatcher | tools.py, deps.py | `ToolDispatcher.dispatch(name, args)` | invalid_tool_args, unauthorized_path, secret_content, sandbox_unavailable | Schema rejects unknown or extra arguments; commands come from the operator only | TESTED, LIVE |
| L08 Speculative execution | specsh.py (+ specsh `--exec`) | `Specsh.exec/commit/discard` | Sandbox setup failure gives BLOCKED; there is never a host fallback | exec timeout 900 s; the process group is killed on timeout | TESTED, LIVE |
| L09 Snapshot and transactions | txn.py, promotion.py | `baseline`, `snapshot_and_verify`, `stage`, `read_staged`, `promote`, `restore_baseline_files`, `rollback` | SHA-256 is verified after restore into scratch. If the check after a commit fails, the verified baseline is restored from the snapshot and the task becomes FAILED. | | TESTED (fault injection), LIVE |
| L10 Compile and verify | tools.py, pipeline.py | `compile`, `run_tests`, `run_benchmark` inside the sandbox | A non-zero exit triggers a repair round; timeout or a missing command gives BLOCKED | | TESTED, LIVE |
| L11 Adversarial tribunal | tribunal.py, review.py, gates.py | `review`, `assess`, `candidate_findings` | Deterministic gates run before votes and cannot be overridden; VETO, BLOCK or malformed replies fail the round | 5 non-author reviews | TESTED, LIVE |
| L12 Approval and promotion | promotion.py, gates.py | `approve(task, operator, candidate_hash)`, `reject` | The baseline, staged bytes, gates and manifest hash (which includes `contract_hash`) are re-checked before promotion. Failures after a commit are classified separately from sandbox outages. | | TESTED, LIVE |
| L13 Audit ledger | ledger.py | `append`, `verify` | Chained SHA-256; tampering is detected; secrets are redacted | 4000-character fields | TESTED, LIVE |
| L14 Session restoration | session.py (operator-authored, reviewed), redact.py, session_validate.py, checkpoint.py | `linum-agent session export|import|migrate` | SessionError. Imported bundles are validated for type, size and paths. Tampering is detected by an unkeyed SHA-256. Imported in-flight tasks resume from DISCOVERING; imported candidates can never be promoted. | Bundles up to 4 MiB, lists up to 5000 items | TESTED; CLI exercised end to end |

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

1. **L03 semantic index.** There is still no semantic index; discovery is bounded lexical search only.
2. **Session integrity.** The integrity hash is unkeyed. It detects corruption and accidental edits, not someone who re-hashes a bundle they can write. A keyed or signed variant would need a key distribution story across hosts.
3. **Ollama.** It uses a non-streaming request. It is still bounded by the total deadline and cancellation, but it has no live deltas or pre-count.
4. **Cockpit highlighting.** Highlighting is line-level (comment, keyword or string lines), not token-level.
5. **Post-commit restore.** The restore covers only the candidate's paths, which is exactly what the upper-dir check permits specsh to write.
