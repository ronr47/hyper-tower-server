#!/usr/bin/env python3
"""VXNQR substrate & workspace gate reporter (TTY ANSI + non-TTY pipe safe)."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

WATCH_DELTA_GATES: Tuple[str, ...] = ("DISK_SDA", "SLOTS_18080")
SLOT_DEBOUNCE_POLLS: int = 2

_STOP_REQUESTED = False


def _handle_stop(_signum: int, _frame: object) -> None:
    global _STOP_REQUESTED
    _STOP_REQUESTED = True


@dataclass(frozen=True)
class GateResult:
    name: str
    target: str
    status: str                # PASS | FAIL | WARN | SKIP
    evidence: str
    duration_ms: Optional[int] = None


@dataclass
class WatchDebounceState:
    committed: Dict[str, Tuple[str, str]]
    pending: Dict[str, Tuple[Tuple[str, str], int]]

    def __init__(self) -> None:
        self.committed = {}
        self.pending = {}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def _ms(start: float) -> int:
    return max(0, int(round((time.monotonic() - start) * 1000.0)))


def check_shield_hash(repo: Path, expected: str) -> GateResult:
    t0 = time.monotonic()
    target = repo / "bin/sovereign_shield"
    if not target.is_file():
        return GateResult("SHIELD_SHA256", "bin/sovereign_shield", "WARN", "missing", _ms(t0))
    actual = sha256_file(target)
    if actual == expected.lower():
        return GateResult("SHIELD_SHA256", "bin/sovereign_shield", "PASS", actual[:12], _ms(t0))
    return GateResult("SHIELD_SHA256", "bin/sovereign_shield", "FAIL", f"got:{actual[:12]}", _ms(t0))


def check_cargo_workspace(repo: Path) -> GateResult:
    t0 = time.monotonic()
    manifest = repo / "maat_cognitive_kernel/Cargo.toml"
    if not manifest.is_file():
        return GateResult("CARGO_WORKSPACE", "maat_cognitive_kernel/Cargo.toml", "WARN", "missing", _ms(t0))
    text = manifest.read_text(encoding="utf-8", errors="replace")
    has_ws = any(line.strip() == "[workspace]" for line in text.splitlines())
    if has_ws:
        return GateResult("CARGO_WORKSPACE", "maat_cognitive_kernel/Cargo.toml", "PASS", "[workspace]", _ms(t0))
    return GateResult("CARGO_WORKSPACE", "maat_cognitive_kernel/Cargo.toml", "WARN", "no [workspace]", _ms(t0))


def _terminate_process_group(proc: subprocess.Popen[str], grace_s: float = 0.5) -> None:
    if proc.poll() is not None:
        return
    try:
        pgid = os.getpgid(proc.pid)
    except ProcessLookupError:
        return
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(pgid, sig)
        except ProcessLookupError:
            return
        deadline = time.monotonic() + grace_s
        while proc.poll() is None and time.monotonic() < deadline:
            time.sleep(0.05)
        if proc.poll() is not None:
            return


def check_cargo_test(repo: Path, enabled: bool, timeout_s: float) -> GateResult:
    manifest = repo / "maat_cognitive_kernel/Cargo.toml"
    target = "maat_cognitive_kernel (offline)"
    if not enabled:
        return GateResult("CARGO_TEST", target, "SKIP", "disabled", None)
    if not manifest.is_file():
        return GateResult("CARGO_TEST", target, "WARN", "manifest missing", 0)
    cargo_bin = shutil.which("cargo")
    if not cargo_bin:
        return GateResult("CARGO_TEST", target, "WARN", "cargo not in PATH", 0)

    cmd = [cargo_bin, "test", "--offline", "--manifest-path", str(manifest)]
    t0 = time.monotonic()
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8", errors="replace") as log_file:
        try:
            proc = subprocess.Popen(
                cmd,
                cwd=str(manifest.parent),
                stdout=log_file,
                stderr=subprocess.STDOUT,
                text=True,
                start_new_session=True,
            )
        except OSError as exc:
            return GateResult("CARGO_TEST", target, "FAIL", exc.__class__.__name__, _ms(t0))

        try:
            rc = proc.wait(timeout=timeout_s)
        except subprocess.TimeoutExpired:
            _terminate_process_group(proc)
            return GateResult("CARGO_TEST", target, "FAIL", f"timeout>{timeout_s:.1f}s", _ms(t0))

        log_file.seek(0)
        lines = [ln.strip() for ln in log_file.read().splitlines() if ln.strip()]

    elapsed = _ms(t0)
    if rc == 0:
        return GateResult("CARGO_TEST", target, "PASS", f"rc=0 dur={elapsed}ms", elapsed)
    reason = lines[-1][:48] if lines else f"rc={rc}"
    return GateResult("CARGO_TEST", target, "FAIL", f"rc={rc} dur={elapsed}ms {reason}", elapsed)


def check_sda_holders() -> GateResult:
    t0 = time.monotonic()
    dev = Path("/dev/sda")
    if not dev.exists():
        return GateResult("DISK_SDA", "/dev/sda", "SKIP", "absent", _ms(t0))
    ro_path = Path("/sys/block/sda/ro")
    ro = ro_path.read_text(encoding="utf-8").strip() if ro_path.is_file() else "?"
    holders_dir = Path("/sys/block/sda/holders")
    holders = sorted(p.name for p in holders_dir.iterdir()) if holders_dir.is_dir() else []
    if ro == "1" and not holders:
        return GateResult("DISK_SDA", "/dev/sda", "PASS", "RO=1 holders=0", _ms(t0))
    return GateResult("DISK_SDA", "/dev/sda", "WARN", f"RO={ro} holders={len(holders)}", _ms(t0))


def _direct_opener() -> urllib.request.OpenerDirector:
    """Opener that ignores HTTP(S)_PROXY so loopback probes never leave the host."""
    return urllib.request.build_opener(urllib.request.ProxyHandler({}))


def check_slots_endpoint(url: str) -> GateResult:
    t0 = time.monotonic()
    try:
        with _direct_opener().open(url, timeout=2.0) as resp:
            body = resp.read(256).decode("utf-8", errors="replace").strip()
            return GateResult("SLOTS_18080", url, "PASS", f"HTTP {resp.status} len={len(body)}", _ms(t0))
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        return GateResult("SLOTS_18080", url, "WARN", exc.__class__.__name__, _ms(t0))


def collect_watch_deltas(
    results: List[GateResult],
    state: WatchDebounceState,
    iteration: int,
    ts: str,
    slot_debounce_polls: int = SLOT_DEBOUNCE_POLLS,
) -> List[str]:
    """Return compact transition lines; SLOTS_18080 requires N consecutive polls."""
    deltas: List[str] = []
    by_name = {r.name: r for r in results}
    threshold = max(1, slot_debounce_polls)

    for name in WATCH_DELTA_GATES:
        res = by_name.get(name)
        if res is None:
            continue
        cur = (res.status, res.evidence)

        if name not in state.committed:
            state.committed[name] = cur
            continue

        prev = state.committed[name]
        if cur == prev:
            state.pending.pop(name, None)
            continue

        if name != "SLOTS_18080" or threshold == 1:
            state.pending.pop(name, None)
            state.committed[name] = cur
            deltas.append(
                f"DELTA {ts} #{iteration:04d} {name} "
                f"{prev[0]}->{cur[0]} {prev[1]}->{cur[1]}"
            )
            continue

        cand, streak = state.pending.get(name, (cur, 0))
        streak = (streak + 1) if cand == cur else 1
        if streak >= threshold:
            state.pending.pop(name, None)
            state.committed[name] = cur
            deltas.append(
                f"DELTA {ts} #{iteration:04d} {name} "
                f"{prev[0]}->{cur[0]} {prev[1]}->{cur[1]} (debounce={streak})"
            )
        else:
            state.pending[name] = (cur, streak)

    return deltas


def _next_rotation_path(audit_path: Path, ts: str) -> Path:
    safe_ts = "".join(ch if ch.isalnum() else "" for ch in ts) or "rot"
    base = Path(f"{audit_path}.{safe_ts}.bak")
    if not base.exists():
        return base
    seq = 1
    while True:
        candidate = Path(f"{audit_path}.{safe_ts}.{seq:03d}.bak")
        if not candidate.exists():
            return candidate
        seq += 1


def _rotate_if_needed(
    audit_path: Path,
    incoming_bytes: int,
    max_bytes: int,
    ts: str,
) -> Optional[Path]:
    if max_bytes <= 0 or not audit_path.exists():
        return None
    try:
        current_size = audit_path.stat().st_size
    except OSError:
        return None
    if current_size + incoming_bytes <= max_bytes:
        return None
    rotated_to = _next_rotation_path(audit_path, ts)
    os.replace(audit_path, rotated_to)
    return rotated_to


def _list_rotated_backups(audit_path: Path) -> List[Path]:
    parent = audit_path.parent
    prefix = f"{audit_path.name}."
    suffix = ".bak"
    if not parent.is_dir():
        return []
    matches = [
        p
        for p in parent.iterdir()
        if p.is_file() and p.name.startswith(prefix) and p.name.endswith(suffix)
    ]
    matches.sort(
        key=lambda p: (p.stat().st_mtime_ns if p.exists() else 0, p.name),
        reverse=True,
    )
    return matches


def _prune_rotated_backups(audit_path: Path, keep_backups: int) -> List[str]:
    keep = max(0, keep_backups)
    errors: List[str] = []
    backups = _list_rotated_backups(audit_path)
    for stale in backups[keep:]:
        try:
            stale.unlink()
        except OSError as exc:
            errors.append(f"PRUNE_ERR path={stale} {exc.__class__.__name__}: {exc}")
    return errors


def build_audit_record(
    results: List[GateResult],
    repo: Path,
    branch: str,
    iteration: int,
    ts: str,
    watch_meta: Optional[str],
    deltas: List[str],
) -> Dict[str, Any]:
    counts = {k: sum(1 for r in results if r.status == k) for k in ("PASS", "FAIL", "WARN", "SKIP")}
    return {
        "ts": ts,
        "host": os.uname().nodename,
        "branch": branch,
        "repo": str(repo),
        "iteration": iteration,
        "watch_meta": watch_meta,
        "counts": counts,
        "deltas": deltas,
        "results": [r.__dict__ for r in results],
    }


def append_ndjson_audit(
    audit_path: Path,
    record: Dict[str, Any],
    max_bytes: int = 0,
    ts: str = "",
    keep_backups: Optional[int] = None,
) -> Tuple[Optional[str], Optional[Path], List[str]]:
    payload = json.dumps(record, separators=(",", ":"), sort_keys=True) + "\n"
    encoded = payload.encode("utf-8")
    rotated_to: Optional[Path] = None
    prune_errors: List[str] = []
    try:
        audit_path.parent.mkdir(parents=True, exist_ok=True)
        rotated_to = _rotate_if_needed(audit_path, len(encoded), max_bytes, ts)
        if rotated_to is not None and keep_backups is not None:
            prune_errors = _prune_rotated_backups(audit_path, keep_backups)
        fd = os.open(str(audit_path), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o644)
        try:
            view = memoryview(encoded)
            written = 0
            while written < len(encoded):
                written += os.write(fd, view[written:])
        finally:
            os.close(fd)
        return None, rotated_to, prune_errors
    except OSError as exc:
        return f"{exc.__class__.__name__}: {exc}", rotated_to, prune_errors


def render_report(
    results: List[GateResult],
    repo: Path,
    branch: str,
    tty: bool,
    watch_meta: Optional[str] = None,
) -> str:
    host = os.uname().nodename
    ts = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%MZ")
    counts = {k: sum(1 for r in results if r.status == k) for k in ("PASS", "FAIL", "WARN", "SKIP")}

    if not tty:
        prefix = f"watch={watch_meta} " if watch_meta else ""
        lines = [f"HEADER {prefix}host={host} branch={branch} repo={repo} ts={ts}"]
        for r in results:
            dur = f"{r.duration_ms}ms" if r.duration_ms is not None else "na"
            lines.append(f"GATE {r.name} status={r.status} dur={dur} target={r.target} evidence={r.evidence}")
        lines.append(
            f"FOOTER pass={counts['PASS']} fail={counts['FAIL']} warn={counts['WARN']} skip={counts['SKIP']}"
        )
        return "\n".join(lines)

    palette = {
        "PASS": "\x1b[32mPASS\x1b[0m",
        "FAIL": "\x1b[31mFAIL\x1b[0m",
        "WARN": "\x1b[33mWARN\x1b[0m",
        "SKIP": "\x1b[90mSKIP\x1b[0m",
    }
    rule = "-" * 86
    watch_part = f"  {watch_meta}" if watch_meta else ""
    out = [
        f"\x1b[1mVXNQR GATE\x1b[0m  {branch}  host:{host}{watch_part}  ts:{ts}",
        rule,
        f"{'GATE':<16} {'TARGET':<38} {'STATUS':<6} {'DUR':<8} {'EVIDENCE'}",
    ]
    for r in results:
        badge = palette.get(r.status, r.status)
        dur = f"{r.duration_ms}ms" if r.duration_ms is not None else "-"
        out.append(f"{r.name:<16} {r.target:<38} {badge:<15} {dur:<8} {r.evidence}")
    out.extend([
        rule,
        f"PASS:{counts['PASS']}  FAIL:{counts['FAIL']}  WARN:{counts['WARN']}  SKIP:{counts['SKIP']}  REPO:{repo}",
    ])
    return "\n".join(out)


def detect_branch(repo: Path) -> str:
    if not shutil.which("git"):
        return "detached/no-git"
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo), "rev-parse", "--abbrev-ref", "HEAD"],
            capture_output=True,
            text=True,
            timeout=2,
        )
    except (subprocess.TimeoutExpired, OSError):
        return "unknown"
    return proc.stdout.strip() if proc.returncode == 0 else "unknown"


def _write_frame_ansi(frame: str, prev_lines: int) -> int:
    lines = frame.splitlines()
    if prev_lines > 0:
        sys.stdout.write(f"\x1b[{prev_lines}F")
    for idx, line in enumerate(lines):
        if idx > 0:
            sys.stdout.write("\n")
        sys.stdout.write(f"\x1b[2K{line}")
    if prev_lines > len(lines):
        for _ in range(prev_lines - len(lines)):
            sys.stdout.write("\n\x1b[2K")
        sys.stdout.write(f"\x1b[{prev_lines - len(lines)}F")
    sys.stdout.write("\n")
    sys.stdout.flush()
    return len(lines)


def check_inference_admission(
    models_url: str = "http://127.0.0.1:18080/v1/models",
    expected_model: str = "qwen3-8b",
    min_ctx: int = 8192,
) -> GateResult:
    t0 = time.monotonic()
    req = urllib.request.Request(models_url, headers={"Accept": "application/json"})
    try:
        with _direct_opener().open(req, timeout=2.0) as resp:
            payload = json.loads(resp.read().decode("utf-8", errors="replace"))
    except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError) as exc:
        return GateResult("LLM_ADMIT_18080", models_url, "FAIL", exc.__class__.__name__, _ms(t0))

    entries = payload.get("data") if isinstance(payload, dict) else None
    if not isinstance(entries, list):
        return GateResult("LLM_ADMIT_18080", models_url, "FAIL", "bad-schema:no data[]", _ms(t0))
    match = next(
        (m for m in entries if isinstance(m, dict) and m.get("id") == expected_model),
        None,
    )
    if match is None:
        return GateResult("LLM_ADMIT_18080", models_url, "FAIL", f"missing:{expected_model}", _ms(t0))

    meta = match.get("meta")
    raw_ctx = meta.get("n_ctx") if isinstance(meta, dict) else None
    try:
        n_ctx = int(raw_ctx or 0)
    except (TypeError, ValueError):
        return GateResult("LLM_ADMIT_18080", models_url, "FAIL", f"bad-n_ctx:{raw_ctx!r}"[:48], _ms(t0))
    if n_ctx < min_ctx:
        return GateResult("LLM_ADMIT_18080", models_url, "WARN", f"{expected_model} n_ctx={n_ctx}<{min_ctx}", _ms(t0))

    return GateResult("LLM_ADMIT_18080", models_url, "PASS", f"{expected_model} n_ctx={n_ctx} loopback", _ms(t0))


def check_inference_admission_gate(args: argparse.Namespace) -> GateResult:
    t0 = time.monotonic()
    if not getattr(args, "check_inference_admission", False):
        return GateResult("INFERENCE_ADMISSION", str(args.slots_url), "SKIP", "disabled", None)
    tools_dir = Path(__file__).resolve().parent
    if str(tools_dir) not in sys.path:
        sys.path.insert(0, str(tools_dir))
    try:
        from inference_admission import AdmissionConfig, check_inference_admission
    except ImportError as exc:
        return GateResult("INFERENCE_ADMISSION", "tools/inference_admission.py", "FAIL", f"import:{exc}", _ms(t0))

    expected_model = getattr(args, "admission_model", None) or getattr(args, "expected_model", "Qwen3-8B-Q4_K_M")
    cfg = AdmissionConfig(
        host=args.admission_host,
        port=args.admission_port,
        expected_model_id=expected_model,
        min_ctx=args.admission_min_ctx,
        profile_dir=args.admission_profile_dir,
    )
    report = check_inference_admission(cfg)
    failed = [c for c in report.checks if c.status != "PASS"]
    evidence = f"receipt={report.receipt[:12]} ctx={report.effective_ctx}"
    if report.passed:
        return GateResult("INFERENCE_ADMISSION", f"{args.admission_host}:{args.admission_port}", "PASS", evidence, _ms(t0))
    codes = ",".join(c.code for c in failed) or "FAILED"
    return GateResult("INFERENCE_ADMISSION", f"{args.admission_host}:{args.admission_port}", "FAIL", f"{codes} {evidence}", _ms(t0))


def models_url_for(slots_url: str) -> str:
    """Derive the OpenAI-compatible /v1/models URL from the --slots-url server."""
    parts = urllib.parse.urlsplit(slots_url)
    return urllib.parse.urlunsplit((parts.scheme, parts.netloc, "/v1/models", "", ""))


def _run_once(repo: Path, args: argparse.Namespace) -> List[GateResult]:
    models_url = args.models_url or models_url_for(args.slots_url)
    return [
        check_shield_hash(repo, args.shield_sha256),
        check_cargo_workspace(repo),
        check_cargo_test(repo, enabled=args.run_cargo_test, timeout_s=args.cargo_timeout),
        check_sda_holders(),
        check_slots_endpoint(args.slots_url),
        check_inference_admission(
            models_url=models_url,
            expected_model=args.expected_model,
            min_ctx=args.min_ctx,
        ),
        check_inference_admission_gate(args),
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description="VXNQR substrate gate reporter")
    parser.add_argument("--repo", default=str(Path(__file__).resolve().parent.parent))
    parser.add_argument(
        "--shield-sha256",
        default="d7f5321544de144f5e0257a4a6b8b39be90964287afa03d8f7c99aa27a5fd03f",
    )
    parser.add_argument("--slots-url", default="http://127.0.0.1:18080/slots")
    parser.add_argument("--models-url", default=None, help="Default: <slots-url server>/v1/models")
    parser.add_argument("--expected-model", default="qwen3-8b", help="Model id that must be served")
    parser.add_argument("--min-ctx", type=int, default=8192, help="Minimum n_ctx for LLM admission")
    parser.add_argument("--run-cargo-test", action="store_true")
    parser.add_argument("--cargo-timeout", type=float, default=120.0)
    parser.add_argument("--watch", action="store_true", help="Poll gates continuously in place")
    parser.add_argument("--interval", type=float, default=1.0, help="Seconds between watch polls")
    parser.add_argument("--max-iterations", type=int, default=0, help="0 = unbounded until signal")
    parser.add_argument(
        "--slot-debounce",
        type=int,
        default=SLOT_DEBOUNCE_POLLS,
        help="Consecutive polls required before emitting SLOTS_18080 watch deltas (min 1)",
    )
    parser.add_argument("--audit-log", type=Path, default=None, help="Append NDJSON audit records")
    parser.add_argument("--audit-max-bytes", type=int, default=0, help="Rotate audit log above N bytes")
    parser.add_argument("--audit-keep-backups", type=int, default=None, help="Retain N rotated .bak logs")
    parser.add_argument("--audit-strict", action="store_true", help="Exit 1 on audit/prune failure")
    parser.add_argument("--json", action="store_true", dest="as_json")
    parser.add_argument("--check-inference-admission", action="store_true", help="Run BYOM admission gate")
    parser.add_argument("--admission-host", default="127.0.0.1")
    parser.add_argument("--admission-port", type=int, default=18080)
    parser.add_argument("--admission-model", default=None)
    parser.add_argument("--admission-min-ctx", type=int, default=8192)
    parser.add_argument("--admission-profile-dir", type=Path, default=Path("/tmp/brave-leo-isolated-profile"))
    parser.add_argument("--plain", action="store_true")
    args = parser.parse_args()

    signal.signal(signal.SIGINT, _handle_stop)
    signal.signal(signal.SIGTERM, _handle_stop)

    repo = Path(args.repo)
    branch = detect_branch(repo)
    tty = sys.stdout.isatty() and not args.plain and not args.as_json
    interval = max(0.1, args.interval)
    slot_debounce = max(1, args.slot_debounce)

    debounce_state = WatchDebounceState()
    prev_lines = 0
    iteration = 0
    last_results: List[GateResult] = []
    audit_failed = False

    if tty and args.watch:
        sys.stdout.write("\x1b[?25l")
        sys.stdout.flush()

    try:
        while not _STOP_REQUESTED:
            iteration += 1
            results = _run_once(repo, args)
            last_results = results
            ts = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%MZ")
            watch_meta = f"watch:{interval:.1f}s#{iteration:04d}" if args.watch else None
            deltas = (
                collect_watch_deltas(results, debounce_state, iteration, ts, slot_debounce_polls=slot_debounce)
                if args.watch
                else []
            )
            record = build_audit_record(results, repo, branch, iteration, ts, watch_meta, deltas)

            if args.audit_log is not None:
                err, rotated_to, prune_errors = append_ndjson_audit(
                    args.audit_log,
                    record,
                    max_bytes=args.audit_max_bytes,
                    ts=ts,
                    keep_backups=args.audit_keep_backups,
                )
                if rotated_to is not None:
                    sys.stderr.write(f"AUDIT_ROTATED from={args.audit_log} to={rotated_to}\n")
                    sys.stderr.flush()
                for perr in prune_errors:
                    audit_failed = True
                    sys.stderr.write(f"{perr}\n")
                    sys.stderr.flush()
                if err is not None:
                    audit_failed = True
                    sys.stderr.write(f"AUDIT_ERR path={args.audit_log} {err}\n")
                    sys.stderr.flush()

            if args.as_json:
                payload = record if args.watch else [r.__dict__ for r in results]
                print(json.dumps(payload, indent=2))
            elif tty and args.watch:
                frame = render_report(results, repo, branch, tty=True, watch_meta=watch_meta)
                prev_lines = _write_frame_ansi(frame, prev_lines)
                for line in deltas:
                    sys.stdout.write(f"{line}\n")
                if deltas:
                    sys.stdout.flush()
            else:
                print(render_report(results, repo, branch, tty=tty, watch_meta=watch_meta))
                for line in deltas:
                    print(line)

            if not args.watch:
                break
            if args.max_iterations > 0 and iteration >= args.max_iterations:
                break

            deadline = time.monotonic() + interval
            while not _STOP_REQUESTED and time.monotonic() < deadline:
                time.sleep(min(0.05, max(0.0, deadline - time.monotonic())))
    finally:
        if tty and args.watch:
            sys.stdout.write("\x1b[?25h")
            sys.stdout.flush()

    gate_failed = any(r.status == "FAIL" for r in last_results)
    return 1 if (gate_failed or (args.audit_strict and audit_failed)) else 0


if __name__ == "__main__":
    raise SystemExit(main())
