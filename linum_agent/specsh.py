"""Adapter for the real specsh CLI (--exec/--commit/--discard/--snapshot/--restore).

All build/test/mutation commands run through `specsh --exec` (user+mount namespace with an
overlay over the repo). There is no host-shell fallback: if the sandbox cannot start, the
result says sandbox_ok=False and callers must treat it as BLOCKED.
"""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional

REPORT_PREFIX = "SPECSH_REPORT "


@dataclass
class SpecshResult:
    argv: List[str]
    exit_code: int
    stdout: str
    stderr: str
    report: Dict[str, Any] = field(default_factory=dict)
    timed_out: bool = False

    @property
    def ok(self) -> bool:
        return self.exit_code == 0 and bool(self.report.get("ok", self.exit_code == 0))

    @property
    def sandbox_ok(self) -> bool:
        return bool(self.report.get("sandbox_ok", False)) and not self.timed_out


def parse_report(stderr: str) -> Dict[str, Any]:
    for line in reversed(stderr.splitlines()):
        if line.startswith(REPORT_PREFIX):
            try:
                data = json.loads(line[len(REPORT_PREFIX):])
            except json.JSONDecodeError:
                return {}
            return data if isinstance(data, dict) else {}
    return {}


def discover_specsh(explicit: Optional[Path]) -> Optional[Path]:
    for cand in (str(explicit) if explicit else "", os.environ.get("SPECSH_BIN", ""), shutil.which("specsh") or ""):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return Path(cand).resolve()
    return None


class Specsh:
    def __init__(self, binary: Optional[Path], scratch_root: Path, branch_base: Path = Path("/tmp/specsh")) -> None:
        self.binary = binary
        self.scratch_root = scratch_root.resolve()
        self.branch_base = branch_base  # where specsh keeps /<branch>/upper (fixed in specsh)

    def _run(self, args: List[str], timeout_s: float, cwd: Optional[Path] = None) -> SpecshResult:
        if self.binary is None:
            return SpecshResult(["specsh", *args], 127, "", "BLOCKED: specsh binary not found")
        argv = [str(self.binary), *args]
        proc = subprocess.Popen(argv, cwd=str(cwd) if cwd else None, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                errors="replace", start_new_session=True)
        try:
            out, err = proc.communicate(timeout=timeout_s)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            out, err = proc.communicate()
            return SpecshResult(argv, 124, out, err + f"\nTIMEOUT after {timeout_s}s", parse_report(err), True)
        return SpecshResult(argv, proc.returncode, out, err, parse_report(err))

    def supports_exec(self) -> bool:
        """New binaries print the --exec usage and exit 2; old ones start a PTY shell (killed)."""
        res = self._run(["--exec"], timeout_s=5.0)
        return res.exit_code == 2 and "usage: specsh --exec" in res.stderr

    def exec(self, branch: str, target: Path, cmd: str, timeout_s: float) -> SpecshResult:
        return self._run(["--exec", branch, str(target), cmd], timeout_s)

    def commit(self, branch: str, target: Path, timeout_s: float = 120.0) -> SpecshResult:
        return self._run(["--commit", branch, str(target)], timeout_s)

    def discard(self, branch: str, timeout_s: float = 60.0) -> SpecshResult:
        return self._run(["--discard", branch], timeout_s)

    def snapshot(self, image: Path, workspace: Path, timeout_s: float = 300.0) -> SpecshResult:
        return self._run(["--snapshot", str(image), str(workspace)], timeout_s)

    def restore_to_scratch(self, image: Path, scratch: Path, timeout_s: float = 300.0) -> SpecshResult:
        """`specsh --restore` deletes its target first, so it is confined to our scratch area."""
        target = scratch.resolve()
        if self.scratch_root not in target.parents:
            return SpecshResult(["specsh", "--restore"], 13, "",
                                f"REFUSED: restore target {target} is outside {self.scratch_root}")
        return self._run(["--restore", str(image), str(target)], timeout_s)
