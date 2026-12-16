from __future__ import annotations

import os
from pathlib import Path
import sys

# llm_kernel lives outside this repository; LLM_KERNEL_ROOT is the folder that holds it.
KERNEL_ROOT = Path(os.environ.get("LLM_KERNEL_ROOT", str(Path.home())))
if str(KERNEL_ROOT) not in sys.path:
    sys.path.insert(0, str(KERNEL_ROOT))

from llm_kernel.contracts import (  # noqa: E402
    GatePolicy,
    KernelSession,
    TransitionRecord,
)
from llm_kernel.qoracle_bridge import (  # noqa: E402
    OracleReading,
    recover_oracle_session,
    submit_oracle_reading,
)
from llm_kernel.runner import (  # noqa: E402
    load_session_from_jsonl,
    write_jsonl_record,
)


class TowerOracleGateway:
    def __init__(
        self,
        session: KernelSession,
        policy: GatePolicy,
        audit_path: Path,
    ) -> None:
        self.session = session
        self.policy = policy
        self.audit_path = audit_path

    @classmethod
    def from_audit_log(
        cls,
        session_id: str,
        session_start_sec: int,
        policy: GatePolicy,
        audit_path: Path,
        initial_last_timestamp_sec: int | None = None,
    ) -> TowerOracleGateway:
        session = load_session_from_jsonl(
            audit_path=audit_path,
            session_id=session_id,
            session_start_sec=session_start_sec,
            initial_last_timestamp_sec=initial_last_timestamp_sec,
        )
        return cls(session=session, policy=policy, audit_path=audit_path)

    def ingest_reading(
        self,
        reading: OracleReading,
        server_now_sec: int,
    ) -> TransitionRecord:
        record = submit_oracle_reading(
            self.session,
            reading,
            server_now_sec=server_now_sec,
            policy=self.policy,
        )
        write_jsonl_record(self.audit_path, record.to_dict())
        return record

    def rollback(self, server_now_sec: int) -> TransitionRecord:
        record = recover_oracle_session(self.session, server_now_sec=server_now_sec)
        write_jsonl_record(self.audit_path, record.to_dict())
        return record
