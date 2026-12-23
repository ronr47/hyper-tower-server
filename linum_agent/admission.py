"""VXNQR admission: static destination policy plus live server checks, fail-closed.

For Hyper-Tower/llama.cpp endpoints the existing `tools/inference_admission.py` evaluator
(loopback-only listener, model identity, context budget, egress control) must also pass.
Its receipt is a SNAPSHOT digest of the state observed at admission time; it is not
cryptographically bound to later requests, and is recorded as such.
"""

from __future__ import annotations

import importlib.util
import os
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import List, Mapping, Optional, Tuple
from urllib.parse import urlparse

from .inference import InferenceError, ServerFacts, probe_server

PROXY_ENV_KEYS: Tuple[str, ...] = ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy")
ALLOWED_PROVIDERS = {"hyper-tower", "llama-cpp", "openai-local", "ollama", "explicit-local"}
VXNQR_PROVIDERS = {"hyper-tower", "llama-cpp"}


@dataclass(frozen=True)
class ProviderSpec:
    name: str
    endpoint: str
    model_id: str
    min_ctx: int = 8192
    allow_non_loopback: bool = False


@dataclass
class AdmissionDecision:
    passed: bool
    reasons: List[str]
    facts: Optional[ServerFacts] = None
    vxnqr_receipt: str = ""
    receipt_kind: str = "snapshot-digest (not bound to subsequent requests)"
    vxnqr_checks: List[str] = field(default_factory=list)


def is_loopback_host(host: Optional[str]) -> bool:
    return host in {"127.0.0.1", "localhost", "::1"}


def check_admission(spec: ProviderSpec, env: Mapping[str, str] = os.environ,
                    reported_ctx: Optional[int] = None,
                    reported_model: Optional[str] = None) -> Tuple[bool, str, List[str]]:
    """Static policy: provider allowlist, loopback-only destination, clean proxy env."""
    reasons: List[str] = []
    if spec.name not in ALLOWED_PROVIDERS:
        reasons.append(f"unsupported_provider:{spec.name}")
    active = [k for k in PROXY_ENV_KEYS if env.get(k)]
    if active:
        reasons.append(f"proxy_env_present:{','.join(active)}")
    parsed = urlparse(spec.endpoint)
    if parsed.scheme not in {"http", "https"}:
        reasons.append(f"invalid_scheme:{parsed.scheme}")
    if not spec.allow_non_loopback and not is_loopback_host(parsed.hostname):
        reasons.append(f"non_loopback_endpoint:{parsed.hostname}")
    if not spec.model_id.strip():
        reasons.append("empty_model_id")
    if reported_model is not None and reported_model != spec.model_id:
        reasons.append(f"model_mismatch:expected={spec.model_id}:actual={reported_model}")
    if reported_ctx is not None and reported_ctx < spec.min_ctx:
        reasons.append(f"insufficient_ctx:min={spec.min_ctx}:actual={reported_ctx}")
    return (not reasons), ("ADMISSION_PASS" if not reasons else "; ".join(reasons)), reasons


def _load_vxnqr(path: Path):
    if not path.is_file():
        return None
    spec = importlib.util.spec_from_file_location("linum_vxnqr_inference_admission", path)
    if spec is None or spec.loader is None:
        return None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


def live_admission(spec: ProviderSpec, vxnqr_path: Path, state_dir: Path,
                   env: Mapping[str, str] = os.environ) -> AdmissionDecision:
    ok, _, reasons = check_admission(spec, env=env)
    if not ok:
        return AdmissionDecision(False, reasons)
    try:
        facts = probe_server(spec.name, spec.endpoint)
    except InferenceError as exc:
        return AdmissionDecision(False, [f"probe_failed:{exc.code}"])
    if spec.model_id not in facts.model_ids:
        reasons.append(f"model_not_served:{spec.model_id}:served={facts.model_ids}")
    if facts.context_capacity is None:
        if spec.min_ctx > 0:
            reasons.append("context_capacity_unknown")
    elif facts.context_capacity < spec.min_ctx:
        reasons.append(f"insufficient_ctx:min={spec.min_ctx}:actual={facts.context_capacity}")
    decision = AdmissionDecision(not reasons, reasons, facts)
    if spec.name in VXNQR_PROVIDERS:
        _apply_vxnqr(decision, spec, vxnqr_path, state_dir)
    return decision


def _apply_vxnqr(decision: AdmissionDecision, spec: ProviderSpec, vxnqr_path: Path, state_dir: Path) -> None:
    mod = _load_vxnqr(vxnqr_path)
    if mod is None:
        decision.passed = False
        decision.reasons.append(f"vxnqr_evaluator_missing:{vxnqr_path}")
        return
    parsed = urlparse(spec.endpoint)
    cfg = mod.AdmissionConfig(host=parsed.hostname or "", port=parsed.port or 80,
                              expected_model_id=spec.model_id, min_ctx=spec.min_ctx, profile_dir=state_dir)
    report = mod.check_inference_admission(cfg)
    decision.vxnqr_receipt = report.receipt
    decision.vxnqr_checks = [f"{c.name}={c.status}:{c.code}" for c in report.checks]
    if not report.passed:
        decision.passed = False
        decision.reasons.extend(f"vxnqr:{c.name}:{c.code}" for c in report.checks if c.status != "PASS")
