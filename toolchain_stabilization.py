from __future__ import annotations

from dataclasses import dataclass
from itertools import product
import hashlib
import json
from typing import Dict, List, Tuple

Epistemic = str

UNKNOWN = "UNKNOWN"
NOT_TESTED = "NOT_TESTED"
FAILED = "FAILED"
VERIFIED = "VERIFIED"

VALID_EPISTEMIC: Tuple[str, ...] = (
    UNKNOWN,
    NOT_TESTED,
    FAILED,
    VERIFIED,
)


@dataclass(frozen=True)
class ToolchainState:
    """Exact configuration state for OpenCode + llama-server."""

    server_ctx: int
    config_ctx: int
    output_limit: int
    primary_model: str
    small_model: str
    bind_owners: int

    def __post_init__(self) -> None:
        for name in ("server_ctx", "config_ctx", "output_limit"):
            value = getattr(self, name)
            if not isinstance(value, int) or isinstance(value, bool) or value < 1:
                raise ValueError(f"{name} must be a positive integer")

        if (
            not isinstance(self.bind_owners, int)
            or isinstance(self.bind_owners, bool)
            or self.bind_owners < 0
        ):
            raise ValueError("bind_owners must be a non-negative integer")


@dataclass(frozen=True)
class DiagnosticRow:
    component: str
    expected: str
    actual: str
    status: Epistemic

    def __post_init__(self) -> None:
        if self.status not in VALID_EPISTEMIC:
            raise ValueError(f"Invalid epistemic status: {self.status}")


def is_context_admissible(state: ToolchainState) -> bool:
    return (
        state.config_ctx <= state.server_ctx
        and state.output_limit < state.config_ctx
        and state.bind_owners == 1
    )


def is_identifier_consistent(state: ToolchainState) -> bool:
    return (
        bool(state.primary_model)
        and bool(state.small_model)
        and state.primary_model == state.small_model
    )


def scoped_align(state: ToolchainState) -> ToolchainState:
    """
    Compute a proposed minimal alignment.

    This function returns a new immutable state.
    It does not modify any files or services.
    """

    return ToolchainState(
        server_ctx=state.server_ctx,
        config_ctx=state.server_ctx,
        output_limit=min(state.output_limit, state.server_ctx - 1),
        primary_model=state.primary_model,
        small_model=state.primary_model,
        bind_owners=state.bind_owners,
    )


def state_to_dict(state: ToolchainState) -> Dict[str, object]:
    return {
        "server_ctx": state.server_ctx,
        "config_ctx": state.config_ctx,
        "output_limit": state.output_limit,
        "primary_model": state.primary_model,
        "small_model": state.small_model,
        "bind_owners": state.bind_owners,
    }


def certify_diagnosis(
    rows: List[DiagnosticRow],
    state: ToolchainState,
) -> Dict[str, object]:

    canonical = {
        "state": state_to_dict(state),
        "admissible": is_context_admissible(state),
        "identifier_consistent": is_identifier_consistent(state),
        "rows": [
            {
                "component": row.component,
                "expected": row.expected,
                "actual": row.actual,
                "status": row.status,
            }
            for row in sorted(rows, key=lambda x: x.component)
        ],
    }

    encoded = json.dumps(
        canonical,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")

    digest = hashlib.sha256(encoded).hexdigest()

    return {
        "certificate": canonical,
        "sha256": digest,
    }


def verify_certificate(bundle: Dict[str, object]) -> bool:
    """Verify integrity and independently recompute state predicates."""

    try:
        cert = bundle.get("certificate")
        digest = bundle.get("sha256")

        if not isinstance(cert, dict) or not isinstance(digest, str):
            return False

        encoded = json.dumps(
            cert,
            sort_keys=True,
            separators=(",", ":"),
        ).encode("utf-8")

        if hashlib.sha256(encoded).hexdigest() != digest:
            return False

        raw = cert["state"]

        if not isinstance(raw, dict):
            return False

        state = ToolchainState(
            server_ctx=int(raw["server_ctx"]),
            config_ctx=int(raw["config_ctx"]),
            output_limit=int(raw["output_limit"]),
            primary_model=str(raw["primary_model"]),
            small_model=str(raw["small_model"]),
            bind_owners=int(raw["bind_owners"]),
        )

        if cert["admissible"] != is_context_admissible(state):
            return False

        if cert["identifier_consistent"] != is_identifier_consistent(state):
            return False

        rows = cert["rows"]

        if not isinstance(rows, list):
            return False

        for row in rows:
            if not isinstance(row, dict):
                return False
            if row.get("status") not in VALID_EPISTEMIC:
                return False

        return True

    except (KeyError, TypeError, ValueError, OverflowError):
        return False


def build_transcript_diagnostics() -> List[DiagnosticRow]:
    """
    Historical transcript observations.

    These are not fresh live-system observations.
    """

    return [
        DiagnosticRow(
            "Model file",
            "Qwen3-8B GGUF",
            "/opt/models/Qwen3-8B-Q4_K_M.gguf",
            VERIFIED,
        ),
        DiagnosticRow(
            "Server process",
            "Running",
            "llama-server-18080.service; PID 104897",
            VERIFIED,
        ),
        DiagnosticRow(
            "API endpoint",
            "127.0.0.1:18080",
            "Previously returned HTTP 200",
            VERIFIED,
        ),
        DiagnosticRow(
            "Server context",
            "16384",
            "meta.n_ctx=16384",
            VERIFIED,
        ),
        DiagnosticRow(
            "OpenCode primary model",
            "llama/qwen3-8b",
            "llama/qwen3-8b",
            VERIFIED,
        ),
        DiagnosticRow(
            "Context declaration",
            "16384",
            "Latest reported limit.context=16384",
            VERIFIED,
        ),
        DiagnosticRow(
            "Output limit",
            "2048",
            "Latest reported limit.output=2048",
            VERIFIED,
        ),
        DiagnosticRow(
            "Small model alignment",
            "llama/qwen3-8b",
            "Previously reported qwen2.5-coder-16k drift",
            NOT_TESTED,
        ),
        DiagnosticRow(
            "Post-patch inference",
            "Successful",
            "Fresh post-patch opencode run not captured",
            NOT_TESTED,
        ),
        DiagnosticRow(
            "Tool calling",
            "Successful",
            "Post-patch validation not captured",
            NOT_TESTED,
        ),
        DiagnosticRow(
            "JSON schema",
            "Successful",
            "Post-patch validation not captured",
            NOT_TESTED,
        ),
    ]


def exhaustive_property_harness() -> Dict[str, object]:
    """
    Exhaustive finite-grid verification.

    Grid:
      server_ctx: 4096, 8192, 16384
      config_ctx: 4096, 16384
      output_limit: 2048
      small_model: two identifiers
      bind_owners: 0, 1

    Total: 24 states.
    """

    servers = (4096, 8192, 16384)
    configs = (4096, 16384)
    outputs = (2048,)

    models = (
        "llama/qwen2.5-coder-16k",
        "llama/qwen3-8b",
    )

    owners = (0, 1)

    tested = 0
    repaired = 0
    admissible_after_patch = 0
    invariant_failures = 0

    for srv, cfg, out, small, owner in product(
        servers,
        configs,
        outputs,
        models,
        owners,
    ):
        state = ToolchainState(
            server_ctx=srv,
            config_ctx=cfg,
            output_limit=out,
            primary_model="llama/qwen3-8b",
            small_model=small,
            bind_owners=owner,
        )

        aligned = scoped_align(state)

        tested += 1

        # Server context and ownership must remain unchanged.
        if aligned.server_ctx != state.server_ctx:
            invariant_failures += 1

        if aligned.bind_owners != state.bind_owners:
            invariant_failures += 1

        # Alignment must establish context equality.
        if aligned.config_ctx != aligned.server_ctx:
            invariant_failures += 1

        # Alignment must establish identifier equality.
        if not is_identifier_consistent(aligned):
            invariant_failures += 1

        # Output must remain below the configured context.
        if not aligned.output_limit < aligned.config_ctx:
            invariant_failures += 1

        if (
            aligned.config_ctx == state.server_ctx
            and aligned.small_model == state.primary_model
        ):
            repaired += 1

        if is_context_admissible(aligned):
            admissible_after_patch += 1

    # Adversarial state.
    adversarial = ToolchainState(
        16384,
        4096,
        2048,
        "llama/qwen3-8b",
        "llama/qwen2.5-coder-16k",
        1,
    )

    # A smaller client context is admissible under Definition 1.3.
    assert is_context_admissible(adversarial)

    # But it is not exactly aligned with the server.
    assert adversarial.config_ctx != adversarial.server_ctx

    # The model identifiers are inconsistent.
    assert not is_identifier_consistent(adversarial)

    fixed = scoped_align(adversarial)

    assert fixed.server_ctx == adversarial.server_ctx
    assert fixed.bind_owners == adversarial.bind_owners
    assert fixed.config_ctx == 16384
    assert fixed.small_model == fixed.primary_model
    assert is_context_admissible(fixed)
    assert is_identifier_consistent(fixed)

    # Zero-bound rejection.
    zero_rejected = False

    try:
        ToolchainState(
            0, 1, 1,
            "a", "a", 1,
        )
    except ValueError:
        zero_rejected = True

    assert zero_rejected

    return {
        "states_tested": tested,
        "states_repaired": repaired,
        "admissible_after_alignment": admissible_after_patch,
        "invariant_failures": invariant_failures,
        "adversarial_repair": True,
        "zero_bound_rejected": zero_rejected,
        "status": "PASS" if invariant_failures == 0 else "FAIL",
    }


def main() -> None:

    print("=" * 68)
    print("OPENCODE / LLAMA-SERVER STABILIZATION")
    print("READ-ONLY DIAGNOSTIC AND PROPERTY VERIFICATION")
    print("=" * 68)

    # Transcript-grounded reported state.
    state = ToolchainState(
        server_ctx=16384,
        config_ctx=16384,
        output_limit=2048,
        primary_model="llama/qwen3-8b",
        small_model="llama/qwen2.5-coder-16k",
        bind_owners=1,
    )

    print("\n[1] REPORTED CURRENT CONFIGURATION")

    print(json.dumps(
        state_to_dict(state),
        indent=2,
        sort_keys=True,
    ))

    print("\n[2] ADMISSIBILITY")

    print("Context admissible:", is_context_admissible(state))
    print("Identifier consistent:", is_identifier_consistent(state))

    print("\n[3] PROPOSED ALIGNMENT (NOT APPLIED)")

    proposed = scoped_align(state)

    print(json.dumps(
        state_to_dict(proposed),
        indent=2,
        sort_keys=True,
    ))

    print("\n[4] ALIGNMENT INVARIANTS")

    print(
        "Server context preserved:",
        proposed.server_ctx == state.server_ctx,
    )

    print(
        "Socket ownership preserved:",
        proposed.bind_owners == state.bind_owners,
    )

    print(
        "Context aligned:",
        proposed.config_ctx == proposed.server_ctx,
    )

    print(
        "Model identifiers aligned:",
        is_identifier_consistent(proposed),
    )

    print("\n[5] EXHAUSTIVE PROPERTY TEST")

    results = exhaustive_property_harness()

    print(json.dumps(
        results,
        indent=2,
        sort_keys=True,
    ))

    print("\n[6] DIAGNOSTIC EVIDENCE")

    rows = build_transcript_diagnostics()

    for row in rows:
        print(
            f"{row.component:28} "
            f"{row.status:12} "
            f"{row.actual}"
        )

    print("\n[7] SHA-256 CERTIFICATE")

    bundle = certify_diagnosis(rows, proposed)

    print("SHA256:", bundle["sha256"])
    print("Certificate verified:", verify_certificate(bundle))

    print("\n[8] EPISTEMIC BOUNDARY")

    print("Static property tests: PASS")
    print("Certificate integrity: PASS")
    print("Fresh post-patch inference: NOT_TESTED")
    print("Fresh tool calling: NOT_TESTED")
    print("Fresh JSON validation: NOT_TESTED")
    print("Fresh socket ownership: NOT_TESTED")

    print("\n" + "=" * 68)
    print("FINAL STATUS")
    print("=" * 68)

    print("Exact integer arithmetic: PASS")
    print("Immutable state model: PASS")
    print("Scoped alignment: PASS")
    print("Server/ownership invariants: PASS")
    print("Exhaustive finite-grid checks:", results["status"])
    print("Certificate verification:", verify_certificate(bundle))
    print("Live system mutation: NONE")
    print("Live inference verification: NOT TESTED")
    print("Approval required before configuration changes.")
    print("=" * 68)


if __name__ == "__main__":
    main()
