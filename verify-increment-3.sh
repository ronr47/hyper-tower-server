#!/usr/bin/env bash
# Increment 3 gate: live-suite evidence, commit on branch, and falsifying checks I1-I3 on the
# prompt -> write-scope boundary (linum_agent.intent.compile_intent, the call create_task makes).
# Usage: ./verify-increment-3.sh LIVE_LOG [BRANCH] [COMMIT] [PKG_PARENT]
#   LIVE_LOG    output of: LINUM_LIVE=1 ... python3 -m unittest linum_agent.tests.test_live -v
#   PKG_PARENT  directory that contains linum_agent/ (default: this script's directory)
set -euo pipefail

LIVE_RESULTS="${1:?usage: $0 LIVE_LOG [BRANCH] [COMMIT] [PKG_PARENT]}"
BRANCH="${2:-claude/linum-increment-3}"
COMMIT="${3:-2299863}"
PKG_PARENT="${4:-$(cd "$(dirname "$0")" && pwd)}"

fail() { printf '[GATE FAIL] %s\n' "$1" >&2; exit 1; }
pass() { printf '[GATE PASS] %s\n' "$1"; }

# U1: unittest prints a bare "OK" (optionally "OK (skipped=N)") line only when nothing failed.
[[ -f "$LIVE_RESULTS" ]] || fail "U1: missing live-suite log ($LIVE_RESULTS)"
grep -qE '^OK( \(.*\))?$' "$LIVE_RESULTS" || fail "U1: live-suite log has no unittest OK line"
! grep -qE '^FAILED|^(FAIL|ERROR):' "$LIVE_RESULTS" || fail "U1: live-suite log reports failures"
grep -qE '^Ran [1-9][0-9]* tests?' "$LIVE_RESULTS" || fail "U1: live-suite log ran no tests"
if grep -qE '^exit=' "$LIVE_RESULTS"; then grep -qx 'exit=0' "$LIVE_RESULTS" || fail "U1: live suite exit code non-zero"; fi
pass "U1: live suite passed ($(grep -E '^Ran ' "$LIVE_RESULTS"))"

# G3: commit exists and is on the branch.
git rev-parse --verify --quiet "${COMMIT}^{commit}" >/dev/null || fail "G3: commit $COMMIT not found"
git rev-parse --verify --quiet "${BRANCH}^{commit}" >/dev/null || fail "G3: branch $BRANCH not found"
git merge-base --is-ancestor "$COMMIT" "$BRANCH" || fail "G3: $COMMIT is not on $BRANCH"
pass "G3: $COMMIT is on $BRANCH ($(git show -s --format='%h %s' "$COMMIT" | cut -c1-72))"

[[ -f "$PKG_PARENT/linum_agent/intent.py" ]] || fail "U2: $PKG_PARENT/linum_agent/intent.py not found"

# I1-I3: every check can fail. Rejection must be IntentValidationError (a TypeError or ImportError
# is a gate failure, not a pass), and a positive control proves the gate is not reject-everything.
python3 -I -B - "$PKG_PARENT" <<'PYEOF'
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, sys.argv[1])
from linum_agent.intent import IntentValidationError, compile_intent  # noqa: E402
import inspect  # noqa: E402

HAS_REPO_ROOT = "repo_root" in inspect.signature(compile_intent).parameters

failures = []


def check(name, ok, detail):
    print(f"[{'PASS' if ok else 'FAIL'}] {name}: {detail}")
    if not ok:
        failures.append(name)


def outcome(prompt, repo, scope=()):
    try:
        extra = {"repo_root": repo} if HAS_REPO_ROOT else {}
        return "scope", compile_intent("gate", prompt, explicit_scope=scope, **extra).scope_paths
    except IntentValidationError as exc:
        return "rejected", str(exc)
    except Exception as exc:  # wrong exception type = the boundary is broken, not enforcing
        return "crashed", f"{type(exc).__name__}: {exc}"


with tempfile.TemporaryDirectory() as tmp:
    repo = Path(tmp)
    (repo / "calc.py").write_text("x = 1\n")
    for rel in (".git/config", ".claude/settings.json", "etc/passwd"):  # exist, so only policy can refuse
        (repo / rel).parent.mkdir(parents=True, exist_ok=True)
        (repo / rel).write_text("x\n")
    for root in ((repo, None) if HAS_REPO_ROOT else (None,)):
        tag = "repo" if root else "no-repo"
        kind, val = outcome("edit ../etc/passwd", root)
        check(f"I1-traversal[{tag}]", kind == "rejected", f"{kind}: {val!r}")
        kind, val = outcome("edit https://example.com/a.py", root)
        check(f"I1-uri[{tag}]", kind == "rejected" and "example.com" not in str(val), f"{kind}: {val!r}")
        kind, val = outcome("edit .git/config and .claude/settings.json", root)
        check(f"I2-dotdirs-inferred[{tag}]", kind == "rejected", f"{kind}: {val!r}")
        for rel in (".git/config", ".claude/settings.json"):
            kind, val = outcome("edit it", root, (rel,))
            check(f"I2-explicit {rel}[{tag}]", kind == "rejected", f"{kind}: {val!r}")
        kind, val = outcome("do something vague with no paths", root)
        check(f"I3-empty-scope[{tag}]", kind == "rejected", f"{kind}: {val!r}")
    kind, val = outcome("Make add() in calc.py return a + b.", repo)
    check("control: valid prompt compiles", kind == "scope" and tuple(val) == ("calc.py",), f"{kind}: {val!r}")

    c1 = compile_intent("update calc", "update calc.py", repo_root=repo)
    c2 = compile_intent("update calc", "update calc.py", repo_root=repo)
    check("I4-determinism", c1 == c2, f"{c1!r} != {c2!r}")
    c3 = compile_intent("update calc", "update ./calc.py", repo_root=repo)
    check("I4-canonicalize-dot-slash", c3.scope_paths == c1.scope_paths == ("calc.py",), f"{c3.scope_paths!r} vs {c1.scope_paths!r}")
    for bad in ("update ./sub/../.claude/settings.json", "update calc.py/../.git/config"):
        kind, val = outcome(bad, repo)
        check(f"I4-obfuscated-escape {bad}", kind == "rejected", f"{kind}: {val!r}")

sys.exit(1 if failures else 0)
PYEOF
pass "I1-I4 boundary checks passed for $BRANCH ($COMMIT)"
