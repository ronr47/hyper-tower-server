"""Runtime configuration: endpoints, per-role models, budgets, and private state paths."""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, Optional

from .models import AgentId

DEFAULT_ENDPOINT = "http://127.0.0.1:18080"
DEFAULT_MODEL = "qwen3-8b"


def default_state_dir() -> Path:
    base = os.environ.get("XDG_STATE_HOME") or str(Path.home() / ".local" / "state")
    return Path(base) / "linum_agent"


def ensure_private_dir(path: Path) -> Path:
    """Create `path` (and parents) and force it to 0700, independent of umask."""
    path.mkdir(parents=True, exist_ok=True)
    os.chmod(path, 0o700)
    return path


@dataclass(frozen=True)
class RoleModel:
    provider: str = "hyper-tower"
    endpoint: str = DEFAULT_ENDPOINT
    model_id: str = DEFAULT_MODEL


@dataclass(frozen=True)
class AgentBudget:
    max_calls: int = 6
    max_completion_tokens: int = 4096
    max_tokens_per_call: int = 700


@dataclass
class Settings:
    repo_root: Path
    state_dir: Path = field(default_factory=default_state_dir)
    specsh_bin: Optional[Path] = None
    default_model: RoleModel = field(default_factory=RoleModel)
    role_models: Dict[AgentId, RoleModel] = field(default_factory=dict)
    budget: AgentBudget = field(default_factory=AgentBudget)
    role_budgets: Dict[AgentId, AgentBudget] = field(default_factory=lambda: {
        AgentId.ENGINEER: AgentBudget(max_calls=4, max_completion_tokens=12000, max_tokens_per_call=3000)})
    request_timeout_s: float = 600.0
    queue_wait_s: float = 900.0
    max_queue: int = 16
    max_repair_rounds: int = 2
    build_cmd: str = ""
    test_cmd: str = ""
    bench_cmd: str = ""
    exec_timeout_s: float = 900.0
    # VXNQR evaluator ships with this installation, independent of the target repo.
    vxnqr_path: Path = field(default_factory=lambda: Path(__file__).resolve().parent.parent
                             / "tools" / "inference_admission.py")

    def budget_for(self, agent: AgentId) -> AgentBudget:
        return self.role_budgets.get(agent, self.budget)

    def model_for(self, agent: AgentId) -> RoleModel:
        return self.role_models.get(agent, self.default_model)

    @property
    def tasks_dir(self) -> Path:
        return self.state_dir / "tasks"

    @property
    def ledger_path(self) -> Path:
        return self.state_dir / "audit_ledger.jsonl"

    @property
    def staging_dir(self) -> Path:
        return self.state_dir / "staging"

    @property
    def snapshots_dir(self) -> Path:
        return self.state_dir / "snapshots"

    @property
    def approvals_dir(self) -> Path:
        return self.state_dir / "approvals"

    def prepare(self) -> "Settings":
        self.repo_root = self.repo_root.resolve()
        for d in (self.state_dir, self.tasks_dir, self.staging_dir, self.snapshots_dir, self.approvals_dir):
            ensure_private_dir(d)
        return self
