"""Deterministic admission checks and TOCTOU receipts for isolated Brave+Leo BYOM."""

from __future__ import annotations

import argparse
import hashlib
import ipaddress
import json
import os
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any, List, Mapping, Optional, Sequence, Tuple

PROXY_ENV_KEYS: Tuple[str, ...] = (
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
)


class AdmissionError(RuntimeError):
    """Typed failure for inference/profile admission violations."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


@dataclass(frozen=True)
class AdmissionConfig:
    host: str = "127.0.0.1"
    port: int = 18080
    expected_model_id: str = "Qwen3-8B-Q4_K_M"
    min_ctx: int = 8192
    profile_dir: Path = Path("/tmp/brave-leo-isolated-profile")
    forbidden_profiles: Tuple[Path, ...] = ()


@dataclass(frozen=True)
class GateCheck:
    name: str
    status: str
    code: str
    detail: str


@dataclass(frozen=True)
class AdmissionReport:
    passed: bool
    checks: Tuple[GateCheck, ...]
    listener_fingerprint: str
    model_id: str
    effective_ctx: int
    receipt: str


def _decode_hex_ip(hex_ip: str) -> str:
    raw = bytes.fromhex(hex_ip)
    if len(raw) == 4:
        return str(ipaddress.IPv4Address(raw[::-1]))
    if len(raw) == 16:
        words = [raw[i : i + 4][::-1] for i in range(0, 16, 4)]
        return str(ipaddress.IPv6Address(b"".join(words)))
    raise AdmissionError("TRANSPORT_ERROR", f"unexpected hex address length: {len(hex_ip)}")


def parse_proc_net_tcp(lines: Sequence[str], target_port: int) -> List[Tuple[str, int, str]]:
    """Return listening (ip, port, state) tuples matching target_port."""
    listeners: List[Tuple[str, int, str]] = []
    for raw_line in lines:
        line = raw_line.strip()
        if not line or line.startswith("sl"):
            continue
        parts = line.split()
        if len(parts) < 4:
            continue
        local_hex = parts[1]
        state = parts[3].upper()
        if state != "0A" or ":" not in local_hex:
            continue
        ip_hex, port_hex = local_hex.rsplit(":", 1)
        try:
            port = int(port_hex, 16)
        except ValueError:
            continue
        if port != target_port:
            continue
        ip = _decode_hex_ip(ip_hex)
        listeners.append((ip, port, state))
    return sorted(set(listeners))


def _is_loopback_ip(ip_str: str) -> bool:
    addr = ipaddress.ip_address(ip_str)
    if isinstance(addr, ipaddress.IPv6Address) and addr.ipv4_mapped is not None:
        return addr.ipv4_mapped.is_loopback
    return addr.is_loopback


def _extract_model_ids(payload: Mapping[str, Any]) -> List[str]:
    data = payload.get("data")
    if not isinstance(data, list):
        return []
    ids: List[str] = []
    for item in data:
        if isinstance(item, Mapping) and isinstance(item.get("id"), str):
            ids.append(item["id"])
    return sorted(ids)


def _extract_slot_ctx(slots_payload: Optional[Sequence[Mapping[str, Any]]]) -> int:
    if not slots_payload:
        return 0
    ctxs: List[int] = []
    for slot in slots_payload:
        if isinstance(slot, Mapping) and isinstance(slot.get("n_ctx"), int):
            ctxs.append(slot["n_ctx"])
    return min(ctxs) if ctxs else 0


def _compute_receipt(
    listener_fingerprint: str,
    model_id: str,
    effective_ctx: int,
    proxy_fingerprint: str,
    profile_resolved: str,
) -> str:
    canonical = json.dumps(
        {
            "ctx": effective_ctx,
            "listener": listener_fingerprint,
            "model": model_id,
            "profile": profile_resolved,
            "proxy": proxy_fingerprint,
        },
        sort_keys=True,
        separators=(",", ":"),
    )
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def evaluate_admission(
    config: AdmissionConfig,
    tcp_lines: Sequence[str],
    models_payload: Mapping[str, Any],
    slots_payload: Optional[Sequence[Mapping[str, Any]]],
    env: Mapping[str, str],
) -> AdmissionReport:
    """Pure admission evaluator returning a TOCTOU receipt when all gates pass."""
    checks: List[GateCheck] = []

    listeners = parse_proc_net_tcp(tcp_lines, config.port)
    non_loopback = [ip for ip, _, _ in listeners if not _is_loopback_ip(ip)]
    has_loopback = any(_is_loopback_ip(ip) for ip, _, _ in listeners)
    listener_fp = hashlib.sha256(json.dumps(listeners).encode("utf-8")).hexdigest()[:16]
    if has_loopback and not non_loopback:
        checks.append(GateCheck("LOOPBACK_ONLY", "PASS", "OK", f"listeners={listeners}"))
    elif not listeners:
        checks.append(GateCheck("LOOPBACK_ONLY", "FAIL", "LOOPBACK_VIOLATION", f"no listener on :{config.port}"))
    else:
        checks.append(GateCheck("LOOPBACK_ONLY", "FAIL", "LOOPBACK_VIOLATION", f"non-loopback={non_loopback}"))

    model_ids = _extract_model_ids(models_payload)
    matched_model = config.expected_model_id if config.expected_model_id in model_ids else ""
    if matched_model:
        checks.append(GateCheck("MODEL_IDENTITY", "PASS", "OK", f"model={matched_model}"))
    else:
        checks.append(
            GateCheck("MODEL_IDENTITY", "FAIL", "MODEL_MISMATCH", f"expected={config.expected_model_id} found={model_ids}")
        )

    effective_ctx = _extract_slot_ctx(slots_payload)
    if effective_ctx >= config.min_ctx:
        checks.append(GateCheck("CONTEXT_BUDGET", "PASS", "OK", f"n_ctx={effective_ctx}>={config.min_ctx}"))
    else:
        checks.append(GateCheck("CONTEXT_BUDGET", "FAIL", "CONTEXT_TOO_SMALL", f"n_ctx={effective_ctx}<{config.min_ctx}"))

    active_proxies = {k: env[k] for k in PROXY_ENV_KEYS if env.get(k, "").strip()}
    no_proxy_val = (env.get("NO_PROXY") or env.get("no_proxy") or "").lower()
    loopback_exempt = any(tok.strip() in {"*", "127.0.0.1", "localhost"} for tok in no_proxy_val.split(","))
    proxy_fp = hashlib.sha256(
        json.dumps({"proxies": sorted(active_proxies.keys()), "exempt": loopback_exempt}).encode("utf-8")
    ).hexdigest()[:16]
    if not active_proxies and loopback_exempt:
        checks.append(GateCheck("EGRESS_CONTROL", "PASS", "OK", "no_proxy_clean"))
    else:
        checks.append(
            GateCheck(
                "EGRESS_CONTROL",
                "FAIL",
                "PROXY_POLLUTION",
                f"active_proxies={sorted(active_proxies.keys())} loopback_exempt={loopback_exempt}",
            )
        )

    profile_resolved = str(config.profile_dir.resolve())
    forbidden_resolved = {str(p.resolve()) for p in config.forbidden_profiles}
    home = Path(env.get("HOME", str(Path.home()))).resolve()
    default_roots = {
        str((home / ".config/google-chrome/Default").resolve()),
        str((home / ".config/BraveSoftware/Brave-Browser/Default").resolve()),
    }
    if profile_resolved == "/" or profile_resolved in forbidden_resolved or profile_resolved in default_roots:
        checks.append(GateCheck("PROFILE_ISOLATION", "FAIL", "PROFILE_UNSAFE", f"forbidden_profile={profile_resolved}"))
    else:
        checks.append(GateCheck("PROFILE_ISOLATION", "PASS", "OK", f"profile={profile_resolved}"))

    passed = all(c.status == "PASS" for c in checks)
    receipt = _compute_receipt(listener_fp, matched_model, effective_ctx, proxy_fp, profile_resolved)
    return AdmissionReport(passed, tuple(checks), listener_fp, matched_model, effective_ctx, receipt)


def verify_receipt(report: AdmissionReport, profile_dir: Path, env: Mapping[str, str], receipt: str) -> bool:
    """Recompute receipt from current environment and compare in constant time."""
    if not report.passed or not receipt:
        return False
    active_proxies = {k: env[k] for k in PROXY_ENV_KEYS if env.get(k, "").strip()}
    no_proxy_val = (env.get("NO_PROXY") or env.get("no_proxy") or "").lower()
    loopback_exempt = any(tok.strip() in {"*", "127.0.0.1", "localhost"} for tok in no_proxy_val.split(","))
    proxy_fp = hashlib.sha256(
        json.dumps({"proxies": sorted(active_proxies.keys()), "exempt": loopback_exempt}).encode("utf-8")
    ).hexdigest()[:16]
    expected = _compute_receipt(
        listener_fingerprint=report.listener_fingerprint,
        model_id=report.model_id,
        effective_ctx=report.effective_ctx,
        proxy_fingerprint=proxy_fp,
        profile_resolved=str(profile_dir.resolve()),
    )
    if len(expected) != len(receipt):
        return False
    diff = 0
    for a, b in zip(expected.encode("ascii"), receipt.encode("ascii")):
        diff |= a ^ b
    return diff == 0


def _fetch_json(url: str, timeout_s: float = 2.0) -> Any:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(url, timeout=timeout_s) as resp:
        raw = resp.read(65536).decode("utf-8", errors="replace")
    return json.loads(raw)


def check_inference_admission(config: AdmissionConfig) -> AdmissionReport:
    """Thin I/O shell for tools/vxnqr_gate.py integration."""
    tcp_path = Path("/proc/net/tcp")
    tcp_lines = tcp_path.read_text(encoding="utf-8", errors="replace").splitlines() if tcp_path.is_file() else []
    base = f"http://{config.host}:{config.port}"
    try:
        models_payload = _fetch_json(f"{base}/v1/models")
    except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError) as exc:
        models_payload = {"_error": f"{exc.__class__.__name__}: {exc}"}
    try:
        slots_payload = _fetch_json(f"{base}/slots")
    except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError):
        slots_payload = None
    if not isinstance(models_payload, Mapping):
        models_payload = {}
    slots_list = slots_payload if isinstance(slots_payload, list) else None
    return evaluate_admission(config, tcp_lines, models_payload, slots_list, os.environ)


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify local inference admission for Brave+Leo BYOM")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=18080)
    parser.add_argument("--expected-model", default="Qwen3-8B-Q4_K_M")
    parser.add_argument("--min-ctx", type=int, default=8192)
    parser.add_argument("--profile-dir", type=Path, default=Path("/tmp/brave-leo-isolated-profile"))
    parser.add_argument("--receipt-out", type=Path, default=None)
    parser.add_argument("--json", action="store_true", dest="as_json")
    args = parser.parse_args()

    cfg = AdmissionConfig(
        host=args.host,
        port=args.port,
        expected_model_id=args.expected_model,
        min_ctx=args.min_ctx,
        profile_dir=args.profile_dir,
    )
    report = check_inference_admission(cfg)
    if args.receipt_out is not None and report.passed:
        args.receipt_out.parent.mkdir(parents=True, exist_ok=True)
        args.receipt_out.write_text(report.receipt + "\n", encoding="utf-8")

    if args.as_json:
        print(
            json.dumps(
                {
                    "passed": report.passed,
                    "model_id": report.model_id,
                    "effective_ctx": report.effective_ctx,
                    "listener_fingerprint": report.listener_fingerprint,
                    "receipt": report.receipt,
                    "checks": [c.__dict__ for c in report.checks],
                },
                indent=2,
            )
        )
    else:
        for c in report.checks:
            print(f"{c.name:<18} {c.status:<4} {c.code:<18} {c.detail}")
        print(f"ADMISSION={'PASS' if report.passed else 'FAIL'} RECEIPT={report.receipt[:16]}")
    return 0 if report.passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
