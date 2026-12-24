"""Data structures for agents, inference records, FSM transitions, and reviews."""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from typing import Any, Dict, List, Optional


class AgentId(str, Enum):
    ARCHITECT = "A01_ARCHITECT"
    ENGINEER = "A02_ENGINEER"
    COMPILER = "A03_COMPILER"
    AUDITOR = "A04_AUDITOR"
    MATHEMATICIAN = "A05_MATHEMATICIAN"
    ASSESSOR = "A06_ASSESSOR"


ALL_AGENTS: List[AgentId] = [
    AgentId.ARCHITECT,
    AgentId.ENGINEER,
    AgentId.COMPILER,
    AgentId.AUDITOR,
    AgentId.MATHEMATICIAN,
    AgentId.ASSESSOR,
]


class TaskState(str, Enum):
    RECEIVED = "RECEIVED"
    DISCOVERING = "DISCOVERING"
    PLANNING = "PLANNING"
    ADMISSION = "ADMISSION"
    IMPLEMENTING = "IMPLEMENTING"
    SNAPSHOT_VERIFICATION = "SNAPSHOT_VERIFICATION"
    BUILDING = "BUILDING"
    TESTING = "TESTING"
    REVIEWING = "REVIEWING"
    ASSESSING = "ASSESSING"
    AWAITING_OPERATOR_APPROVAL = "AWAITING_OPERATOR_APPROVAL"
    COMMITTED = "COMMITTED"
    DENIED = "DENIED"
    BLOCKED = "BLOCKED"
    FAILED = "FAILED"
    ROLLED_BACK = "ROLLED_BACK"
    INTERRUPTED = "INTERRUPTED"


TERMINAL_STATES = {
    TaskState.COMMITTED,
    TaskState.DENIED,
    TaskState.BLOCKED,
    TaskState.FAILED,
    TaskState.ROLLED_BACK,
    TaskState.INTERRUPTED,
}


class Verdict(str, Enum):
    PASS = "PASS"
    VETO = "VETO"
    BLOCK = "BLOCK"


NON_RESUMABLE_PARKED = {TaskState.AWAITING_OPERATOR_APPROVAL}


@dataclass
class InferenceResult:
    provider: str
    endpoint: str
    model_id: str
    prompt_tokens: int
    completion_tokens: int
    context_capacity: int
    latency_ms: float
    throughput_tok_s: float
    content: str
    raw_valid: bool


@dataclass
class ReviewRecord:
    task_id: str
    baseline_hash: str
    candidate_hash: str
    reviewer: AgentId
    verdict: Verdict
    observed_evidence: List[str]
    material_objections: List[str]


@dataclass
class TransitionRecord:
    from_state: str
    to_state: str
    reason: str
    timestamp: str


@dataclass
class TaskRecord:
    task_id: str
    run_id: str
    title: str
    prompt: str
    target_paths: List[str] = field(default_factory=list)
    state: TaskState = TaskState.RECEIVED
    baseline_hash: str = ""
    candidate_hash: str = ""
    snapshot_receipt: str = ""
    snapshot_verified: bool = False
    rollback_verified: bool = False
    operator_approved: bool = False
    repair_round: int = 0
    max_repair_rounds: int = 2
    blocked_reason: str = ""
    author: str = "A02_ENGINEER"
    branch_id: str = ""
    baseline_files: Dict[str, Optional[str]] = field(default_factory=dict)
    candidate_files: Dict[str, str] = field(default_factory=dict)
    transitions: List[TransitionRecord] = field(default_factory=list)
    reviews: List[ReviewRecord] = field(default_factory=list)
    artifacts: Dict[str, Any] = field(default_factory=dict)
    transaction_id: str = ""
    snapshot_hash: str = ""
    tool_permissions: List[str] = field(default_factory=list)
    build_evidence: Dict[str, Any] = field(default_factory=dict)
    test_evidence: Dict[str, Any] = field(default_factory=dict)
    security_findings: List[str] = field(default_factory=list)
    candidate_manifest_hash: str = ""
    intent: Dict[str, Any] = field(default_factory=dict)
    contract_hash: str = ""
