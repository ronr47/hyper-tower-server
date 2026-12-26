"""Transaction workflow: baseline, snapshot verification, sandboxed apply/build/test,
promotion (specsh --commit) and verified rollback (specsh --discard + baseline re-hash).

The repository is never written except by `specsh --commit` after operator approval.
"""

from __future__ import annotations

import hashlib
import os
import shlex
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, Iterable, Optional, Tuple

from .policy import MAX_FILE_BYTES, check_write_scope
from .specsh import Specsh, SpecshResult


def sha256_file(path: Path) -> Optional[str]:
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None


def digest_map(files: Dict[str, Optional[str]], head: str = "") -> str:
    h = hashlib.sha256(head.encode("utf-8"))
    for rel in sorted(files):
        h.update(f"\x00{rel}\x00{files[rel] or 'ABSENT'}".encode("utf-8"))
    return h.hexdigest()


def git_head(repo: Path) -> str:
    try:
        res = subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], capture_output=True,
                             text=True, timeout=10, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return "UNKNOWN"
    return res.stdout.strip() if res.returncode == 0 else "UNKNOWN"


@dataclass
class SnapshotEvidence:
    image: str
    verified: bool
    detail: str
    restore_exit: int


class Transaction:
    def __init__(self, repo: Path, specsh: Specsh, work_dir: Path, task_id: str, scope: list) -> None:
        self.repo = repo.resolve()
        self.specsh = specsh
        self.dir = work_dir / task_id
        self.task_id = task_id
        self.scope = list(scope)
        self.dir.mkdir(parents=True, exist_ok=True, mode=0o700)

    def baseline(self, paths) -> Dict[str, Optional[str]]:
        return {rel: sha256_file(check_write_scope(self.repo, rel, self.scope)) for rel in sorted(set(paths))}

    def snapshot_and_verify(self, baseline: Dict[str, Optional[str]], image_dir: Path) -> SnapshotEvidence:
        scope_dir = self.dir / "scope"
        shutil.rmtree(scope_dir, ignore_errors=True)
        scope_dir.mkdir(mode=0o700)
        for rel, digest in baseline.items():
            if digest is not None:
                dst = scope_dir / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(self.repo / rel, dst)
        image = image_dir / f"{self.task_id}.ll"
        snap = self.specsh.snapshot(image, scope_dir)
        if snap.exit_code != 0:
            return SnapshotEvidence(str(image), False, f"snapshot failed: {snap.stderr.strip()[-300:]}", snap.exit_code)
        return self.verify_image(image, baseline)

    def verify_image(self, image: Path, baseline: Dict[str, Optional[str]]) -> SnapshotEvidence:
        verify_dir = self.dir / "verify" / "scope"
        shutil.rmtree(verify_dir.parent, ignore_errors=True)
        verify_dir.parent.mkdir(mode=0o700)
        res = self.specsh.restore_to_scratch(image, verify_dir)
        if res.exit_code != 0:
            return SnapshotEvidence(str(image), False, f"restore failed: {res.stderr.strip()[-300:]}", res.exit_code)
        for rel, digest in baseline.items():
            if digest is not None and sha256_file(verify_dir / rel) != digest:
                return SnapshotEvidence(str(image), False, f"sha256 mismatch after restore: {rel}", 0)
        return SnapshotEvidence(str(image), True, f"restored {len(baseline)} scope entries; sha256 equal", 0)

    def stage(self, files: Dict[str, str]) -> Dict[str, str]:
        staged = self.dir / "candidate"
        shutil.rmtree(staged, ignore_errors=True)
        staged.mkdir(mode=0o700)
        digests: Dict[str, str] = {}
        for rel, content in sorted(files.items()):
            check_write_scope(self.repo, rel, self.scope)
            data = content.encode("utf-8")
            if len(data) > MAX_FILE_BYTES:
                raise ValueError(f"candidate file too large: {rel} ({len(data)} bytes)")
            dst = staged / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(data)
            digests[rel] = hashlib.sha256(data).hexdigest()
        return digests

    def read_staged(self, digests: Dict[str, str]) -> Dict[str, str]:
        """The staged candidate bytes, each verified against its recorded SHA-256 (ValueError if not)."""
        staged = self.dir / "candidate"
        out: Dict[str, str] = {}
        for rel, digest in sorted(digests.items()):
            check_write_scope(self.repo, rel, self.scope)
            if sha256_file(staged / rel) != digest:
                raise ValueError(f"staged candidate does not match recorded sha256: {rel}")
            out[rel] = (staged / rel).read_text(encoding="utf-8")
        return out

    def _apply_script(self, files: Dict[str, str]) -> str:
        staged = self.dir / "candidate"
        lines = ["set -euo pipefail"]
        for rel in sorted(files):
            mode = "0755" if (self.repo / rel).is_file() and (self.repo / rel).stat().st_mode & 0o111 else "0644"
            lines.append(f"install -D -m {mode} {shlex.quote(str(staged / rel))} {shlex.quote(rel)}")
        return "\n".join(lines)

    def run(self, branch: str, files: Dict[str, str], cmd: str, timeout_s: float) -> SpecshResult:
        script = self._apply_script(files) + (f"\n{cmd}" if cmd.strip() else "")
        return self.specsh.exec(branch, self.repo, script, timeout_s)

    def promote(self, branch: str, files: Dict[str, str], digests: Dict[str, str],
                baseline: Optional[Dict[str, Optional[str]]] = None) -> SpecshResult:
        """Apply-only exec (no build outputs), check the upper dir exactly, then --commit."""
        res = self.run(branch, files, "", 300.0)
        if not (res.ok and res.sandbox_ok):
            return res
        upper = self.specsh.branch_base / branch / "upper"
        found = {str(p.relative_to(upper)) for p in upper.rglob("*") if p.is_file()} if upper.is_dir() else set()
        if found != set(digests) or any(sha256_file(upper / r) != d for r, d in digests.items()):
            self.specsh.discard(branch)
            return SpecshResult(res.argv, 65, "", f"upper dir mismatch: found={sorted(found)}",
                                {"ok": False, "sandbox_ok": True, "repo_mutated": False})
        com = self.specsh.commit(branch, self.repo)
        if com.ok and any(sha256_file(self.repo / r) != d for r, d in digests.items()):
            restored, detail = (self.restore_baseline_files(baseline, digests) if baseline is not None
                                else (False, "no baseline supplied; repository left as committed"))
            return SpecshResult(com.argv, 66, com.stdout, f"{com.stderr}\npost-commit hash mismatch; {detail}",
                                {"ok": False, "sandbox_ok": True, "repo_mutated": True,
                                 "baseline_restored": restored, "detail": detail})
        return com

    def restore_baseline_files(self, baseline: Dict[str, Optional[str]], paths: Iterable[str]) -> Tuple[bool, str]:
        """Put the verified baseline back over `paths` after a failed promotion: re-restore the HTLFS
        snapshot into scratch, re-verify every baseline sha256, copy atomically, then verify the repo."""
        image = self.dir.parent.parent / "snapshots" / f"{self.task_id}.ll"
        ev = self.verify_image(image, baseline)
        if not ev.verified:
            return False, f"baseline snapshot unusable ({ev.detail}); repository left as committed"
        src = self.dir / "verify" / "scope"
        paths = sorted(paths)
        for rel in paths:
            target = check_write_scope(self.repo, rel, self.scope)
            if baseline.get(rel) is None:
                if target.exists():
                    target.unlink()  # file did not exist at baseline
                continue
            tmp = target.with_name(f".{target.name}.linum-restore")
            shutil.copyfile(src / rel, tmp)
            if target.exists():
                os.chmod(tmp, target.stat().st_mode & 0o7777)
            os.replace(tmp, target)
        bad = [rel for rel in paths if sha256_file(self.repo / rel) != baseline.get(rel)]
        if bad:
            return False, f"baseline restore incomplete, sha256 mismatch: {bad}"
        return True, f"baseline restored from verified snapshot over {len(paths)} path(s); sha256 verified"

    def rollback(self, branch: str, baseline: Dict[str, Optional[str]]) -> tuple:
        res = self.specsh.discard(branch)
        unchanged = all(sha256_file(self.repo / r) == d for r, d in baseline.items())
        gone = not (self.specsh.branch_base / branch).exists()
        return res, (res.ok and unchanged and gone), f"discard_ok={res.ok} branch_gone={gone} repo_scope_unchanged={unchanged}"
