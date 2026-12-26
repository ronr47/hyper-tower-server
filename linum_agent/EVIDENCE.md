# LINUM SOVEREIGN AGENT: evidence register (2026-12-24)

These labels follow the brief:
- DEFINED: specified only.
- IMPLEMENTED: code exists.
- TESTED: passes the fixture-based unit tests.
- LIVE_VERIFIED: ran against real llama-server or real specsh.
- MEASURED: an observed number.
- BLOCKED: a host dependency is missing.

Commands that produced this evidence, run from the repository root:

```
python3 -m unittest discover -s linum_agent/tests -t . -p 'test_unit*.py'      # Ran 23, OK
LINUM_LIVE=1 SPECSH_BIN=<specsh with --exec> python3 -m unittest linum_agent.tests.test_live -v
                                                                                # Ran 3, OK in 224.9 s (after AppArmor userns rule)
```

The fixture tests were checked by mutation. Making VETO non-blocking failed 3 tests. Making the scope check fail open failed 2 more.

## Subsystems

| Subsystem | Module | Status | Evidence |
|---|---|---|---|
| Six agents with their own identity, context, budget and evidence | agents.py, prompts.py | LIVE_VERIFIED | Each of A01–A06 made a real qwen3-8b call on :18080 and returned role-specific JSON. There were 6 distinct system prompts (fixture test). |
| Single-slot bounded FIFO queue | scheduler.py | LIVE_VERIFIED | `total_slots=1` was read from /props. Live max_observed_running was 1. QUEUE_FULL and QUEUE_TIMEOUT are tested. |
| Inference layer (no substitution, no cloud) | inference.py | LIVE_VERIFIED | Model identity was checked on every response. A substituted model goes to BLOCKED (tested). There is no fallback path. |
| VXNQR admission | admission.py, tools/inference_admission.py | LIVE_VERIFIED | LOOPBACK_ONLY, MODEL_IDENTITY, CONTEXT_BUDGET, EGRESS_CONTROL and PROFILE_ISOLATION all passed. The receipt is labelled "snapshot-digest (not bound to subsequent requests)". |
| Throughput and latency (qwen3-8b, :18080) | inference.py | MEASURED | First run, host under load (loadavg about 4–5): 5.7–6.6 tok/s, 8.5–14.7 s per call. Second run: 9.3–10.0 tok/s, 2.1–6.6 s per call. Each call had about 95 prompt tokens and 19–27 completion tokens. |
| Typed tools with argument validation | tools.py | TESTED | All 13 tools exist. Unknown tools, extra arguments, wrong types and model-chosen commands are rejected. |
| Path and scope policy | policy.py | TESTED | Absolute paths, `..`, symlink escapes, NUL, .git/.env and out-of-scope paths are rejected. This fixes the draft's fail-open bug. |
| Snapshot plus verification (specsh HTLFS) | txn.py | LIVE_VERIFIED | The real specsh snapshot was restored into scratch and its SHA-256 matched. A one-byte corruption was detected. A restore never targets the repository. |
| Sandboxed build, test and promotion (`specsh --exec`) | specsh.py, txn.py | LIVE_VERIFIED | With the AppArmor `userns` profile for ~/.cargo/bin/specsh in place: the build and tests passed inside the sandbox, the operator approved, `--commit` ran, and the hashes were checked after promotion. Without the profile, the pipeline reports BLOCKED (specsh exit 112) and never falls back to the host. |
| specsh `--exec/--commit/--discard` CLI | specsh repo, branch feat/specsh-exec-cli | TESTED | 15/15 cargo tests pass and clippy is clean. Live: setup failure gives sandbox_ok=false and rc 112. |
| Five non-author reviews (PASS, VETO, BLOCK) | review.py, pipeline.py | LIVE_VERIFIED | Live: A01, A03, A04, A05 and A06 each voted PASS on candidate e29f0276…, then the A06 assessment passed. The rules (VETO, BLOCK, author exclusion, malformed reply, stale reviews) are covered by the fixture tests. |
| FSM, persistence, resume | fsm.py, engine.py | LIVE_VERIFIED (partial) | The live run went RECEIVED→…→BUILDING→BLOCKED, with a reason on each step. Crash detection uses flock and resume is tested. |
| Verified rollback | txn.py | LIVE_VERIFIED | Live: discard_ok, branch_gone and repo_scope_unchanged were all true. |
| Operator approval and promotion | engine.py, cli.py | LIVE_VERIFIED | Live: the run reached AWAITING_OPERATOR_APPROVAL, approval with the exact candidate hash led to COMMITTED, and the repo file now holds `a + b`. A source change after review leads to BLOCKED (tested). |
| Ledger (hash chain, 0600, redaction) | ledger.py | LIVE_VERIFIED | `verify` passed after the live run. Tampering is detected and secrets are redacted (tested). |
| Terminal cockpit | cockpit.py, telemetry.py | IMPLEMENTED | Curses UI with 10 panes. CPU and RAM come from /proc. GPU shows the xe frequency with util=UNKNOWN. It has not been driven by an automated test. |

## The 19 hard acceptance checks

| # | Check | Test | Result |
|---|---|---|---|
| 1 | Model admission rejection | test_model_admission_rejection | PASS |
| 2 | Model substitution | test_model_substitution_rejected | PASS |
| 3 | Queue / single slot | test_single_slot_serializes_and_bounds_queue, live agents | PASS |
| 4 | Unauthorized filesystem access | test_unauthorized_filesystem_access | PASS |
| 5 | Invalid tool arguments | test_invalid_tool_arguments | PASS |
| 6 | Malformed model response | test_malformed_architect_response_blocks, test_malformed_reviewer_response_is_block_verdict | PASS |
| 7 | Compiler failure | test_compiler_failure_fails_after_repairs_and_rolls_back | PASS |
| 8 | Test failure | test_test_failure | PASS |
| 9 | Reviewer veto | test_reviewer_veto_blocks_promotion | PASS |
| 10 | Stale review invalidation | test_stale_reviews_invalidated_when_candidate_changes | PASS |
| 11 | Snapshot corruption | test_snapshot_verified_then_corruption_detected (real specsh) | PASS |
| 12 | Verified rollback | test_operator_reject_rolls_back_verified, live pipeline | PASS |
| 13 | Process interruption and resume | test_process_interruption_detected_and_resumed | PASS |
| 14 | Source change after review | test_source_change_after_review_blocks_promotion | PASS |
| 15 | Sandbox unavailable, no host fallback | test_sandbox_unavailable_blocks_without_host_fallback, live | PASS |
| 16 | Unscoped patch | test_unscoped_patch_rejected | PASS |
| 17 | Ledger tamper detection and secret redaction | test_chain_permissions_secrets_and_tamper_detection | PASS |
| 18 | Cancel | test_cancel_marks_interrupted | PASS |
| 19 | End-to-end live run with six agents, approval and commit | test_live_full_pipeline | PASS (live) |

## Known limits

- **Sandbox.** The sandbox depends on the root-installed AppArmor profile `/etc/apparmor.d/specsh` (userns for ~/.cargo/bin/specsh). If it is removed, sandboxed stages report BLOCKED.
- **specsh branch.** `--exec` lives on specsh branch feat/specsh-exec-cli (b999075), which is not yet merged or pushed.
- **HTLFS integrity.** File modes are not preserved. The per-entry check is FNV-1a, so the agent adds its own SHA-256 comparison.
- **File size.** pipeline.py is 229 lines, over the 200-line target. It was kept as one unit so that stage control flow stays readable.

## Increment 2: runtime hardening (branch claude/linum-runtime-hardening)

What changed:
- Reads are now covered by the protected-path policy: keys, credentials, VCS internals, caches, build output and other worktrees are never listed or read.
- Discovery is bounded.
- New `inspect_dependencies` tool.
- New HTTP transport that never follows redirects and has no proxy path.
- Requests stream, with a total deadline and cancellation in the middle of a request.
- Context capacity comes from `/slots` and `/props`, and prompt tokens are counted exactly before each call.
- Deterministic candidate gates that model votes cannot override.
- A candidate manifest that binds the task, transaction, baseline, candidate, snapshot, permissions, build and test evidence and review receipts.
- The exec branch is cleaned up after commit.

Layer-by-layer status is in `ARCHITECTURE.md`.

| Check | Command or test | Result |
|---|---|---|
| Unit and regression tests | `python3 -m unittest discover -s linum_agent/tests -t . -p 'test_unit*.py'` | Ran 37, OK |
| Mutation: gate disabled | `gates.candidate_findings` returns [] | Caught: a candidate with a leaked key would reach approval |
| Mutation: deadline watchdog disabled | `localhttp._Watchdog` never fires | Caught by test_total_deadline_not_per_read |
| Mutation: branch not cleaned after commit | discard targets the wrong branch | Caught by the happy-path assertion |
| Live suite, real qwen3-8b on :18080 plus specsh | `LINUM_LIVE=1 SPECSH_BIN=~/.cargo/bin/specsh python3 -m unittest linum_agent.tests.test_live -v` | Ran 3, OK in 256.6 s, then approved and COMMITTED |
| Token count matches the server | `/apply-template` + `/tokenize` against `usage.prompt_tokens` | 36 = 36 (MEASURED) |
| Live streamed throughput | 6 agent calls | 4.9–6.0 tok/s, 3.2–10.1 s per call (MEASURED; the host was also running the job) |

## Increment 3: L01 intent, L14 sessions, verified post-commit restore, F1–F8 cockpit (branch claude/linum-increment-3)

**Operator-authored modules.** `intent.py`, `session.py` and their tests were added exactly as provided, and the provided tests pass. Review then found these defects, all fixed with regression tests:

- **intent.py: inferred scope silently rewrote paths.**
  - `../etc/passwd` became `etc/passwd`.
  - A URL became write scope.
  - `.claude/…` and `.git/…` lost their leading dot, so they bypassed the forbidden-part check.
  - An empty scope compiled and then BLOCKED later in the pipeline.
- **session.py: redaction was wrong in both directions.**
  - Substring key matching redacted `author`, `max_tokens_per_call` and `prompt_tokens`.
  - Seven fields were never sanitized.
  - Imports were not type-, size- or path-validated.
- **Promotion (pre-existing).**
  - A failed post-commit hash check left the repository changed.
  - Upper-dir and post-commit mismatches were misreported as "sandbox unavailable".

| Check | Command or test | Result |
|---|---|---|
| All fixture tests | `python3 -m unittest discover -s linum_agent/tests -t . -p 'test_*.py'` | 57 run, OK (3 live tests skipped without LINUM_LIVE) |
| Mutation: baseline restore made a no-op | `restore_baseline_files` returns success without restoring | Caught |
| Mutation: 65 reported as a sandbox outage | Empty report on upper-dir mismatch | Caught (BLOCKED instead of FAILED) |
| Real curses cockpit in a pty | F1–F8 keys then `q`, at 100x30 and 50x20 | exit 0, no traceback |
| CLI, end to end | `submit` (inferred scope), rejected intent, `session export/migrate/import`, tampered import, `cockpit --headless` | As expected: rc 2 on rejection or tampering, 0600 bundle, no system prompts in it |
| Live suite, qwen3-8b on :18080 plus specsh | `LINUM_LIVE=1 SPECSH_BIN=~/.cargo/bin/specsh python3 -m unittest linum_agent.tests.test_live -v` | Ran 3, OK in 250.3 s; 5/5 PASS; approved, then COMMITTED; `/tmp/specsh` empty afterwards (branch cleanup verified live) |
| Live streamed throughput | 6 agent calls | 9.5–10.1 tok/s, 1.9–5.8 s per call (MEASURED) |
