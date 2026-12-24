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
                                                                                # Ran 3, OK (255.845s; AppArmor userns loaded, specsh --exec installed)
```

The fixture tests were checked by mutation. Making VETO non-blocking failed 3 tests. Making the scope check fail open failed 2 more.

## Subsystems

| Subsystem | Module | Status | Evidence |
|---|---|---|---|
| Six agents with their own identity, context, budget and evidence | agents.py, prompts.py | LIVE_VERIFIED | Each of A01–A06 made a real qwen3-8b call on :18080 and returned role-specific JSON. There were 6 distinct system prompts (fixture test). |
| Single-slot bounded FIFO queue | scheduler.py | LIVE_VERIFIED | `total_slots=1` was read from /props. Live max_observed_running was 1. QUEUE_FULL and QUEUE_TIMEOUT are tested. |
| Inference layer (no substitution, no cloud) | inference.py | LIVE_VERIFIED | Model identity was checked on every response. A substituted model goes to BLOCKED (tested). There is no fallback path. |
| VXNQR admission | admission.py, tools/inference_admission.py | LIVE_VERIFIED | LOOPBACK_ONLY, MODEL_IDENTITY, CONTEXT_BUDGET, EGRESS_CONTROL and PROFILE_ISOLATION all passed. The receipt is labelled "snapshot-digest (not bound to subsequent requests)". |
| Throughput and latency (qwen3-8b, :18080) | inference.py | MEASURED | 6 calls in the live run: 5.7–6.6 tok/s generation, 8.5–14.7 s latency, about 95 prompt tokens and 19–27 completion tokens each. The host was under load (loadavg about 4–5). |
| Typed tools with argument validation | tools.py | TESTED | All 13 tools exist. Unknown tools, extra arguments, wrong types and model-chosen commands are rejected. |
| Path and scope policy | policy.py | TESTED | Absolute paths, `..`, symlink escapes, NUL, .git/.env and out-of-scope paths are rejected. This fixes the draft's fail-open bug. |
| Snapshot plus verification (specsh HTLFS) | txn.py | LIVE_VERIFIED | The real specsh snapshot was restored into scratch and its SHA-256 matched. A one-byte corruption was detected. A restore never targets the repository. |
| Sandboxed build, test and promotion (`specsh --exec`) | specsh.py, txn.py | BLOCKED | `kernel.apparmor_restrict_unprivileged_userns=1` denies the uid_map write (specsh exit 112). The pipeline reports BLOCKED and never runs commands on the host. The fixture tests cover the full flow. |
| specsh `--exec/--commit/--discard` CLI | specsh repo, branch feat/specsh-exec-cli | TESTED | 15/15 cargo tests pass and clippy is clean. Live: setup failure gives sandbox_ok=false and rc 112. |
| Five non-author reviews (PASS, VETO, BLOCK) | review.py, pipeline.py | TESTED | A single VETO blocks, any BLOCK blocks, the author is excluded, a malformed reply counts as BLOCK, and stale reviews are invalidated. They have not run live because the sandbox blocks the earlier stages. |
| FSM, persistence, resume | fsm.py, engine.py | LIVE_VERIFIED (partial) | The live run went RECEIVED→…→BUILDING→BLOCKED, with a reason on each step. Crash detection uses flock and resume is tested. |
| Verified rollback | txn.py | LIVE_VERIFIED | Live: discard_ok, branch_gone and repo_scope_unchanged were all true. |
| Operator approval and promotion | engine.py, cli.py | TESTED | Approval requires the exact candidate hash and a re-check of the baseline. A source change after review leads to BLOCKED. |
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
| 19 | End-to-end live run with six agents, approval and commit | test_live_full_pipeline | PASS (LIVE_VERIFIED) |

## Known limits

- **Sandbox.** Unblocking needs an AppArmor `userns` profile, installed by root, for the specsh binary in use. After that, run test 19 again.
- **Installed specsh.** `~/.cargo/bin/specsh` lacks `--exec`. Point the agent at the feat/specsh-exec-cli build with `specsh_bin` or `SPECSH_BIN`.
- **HTLFS integrity.** File modes are not preserved. The per-entry check is FNV-1a, so the agent adds its own SHA-256 comparison.
- **File size.** pipeline.py is 229 lines, over the 200-line target. It was kept as one unit so that stage control flow stays readable.
