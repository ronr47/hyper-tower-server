from __future__ import annotations

from collections import deque
from dataclasses import dataclass, field
from enum import Enum
import hashlib
import json
import os
from pathlib import Path
import shlex


class Decision(str, Enum):
    ALLOW = "ALLOW"
    PROMPT = "PROMPT"
    DENY = "DENY"


@dataclass(frozen=True)
class PolicyResult:
    decision: Decision
    reason: str
    normalized_cmd: str


READONLY_BINARIES: frozenset[str] = frozenset({
    "ls", "ll", "la", "cat", "head", "tail", "wc", "rg", "grep", "find",
    "git", "diff", "stat", "file", "pwd", "which", "env", "printenv",
    "pytest", "python", "python3", "ruff", "mypy", "cargo", "rustc", "jq",
})

PROMPT_BINARIES: frozenset[str] = frozenset({
    "sudo", "su", "doas", "rm", "mv", "cp", "chmod", "chown", "ln", "mkdir",
    "touch", "install", "tee", "sed", "awk", "python", "python3", "bash", "sh",
    "curl", "wget", "nc", "ncat", "socat", "ssh", "scp", "rsync", "pip", "uv",
    "npm", "pnpm", "cargo", "git",
})

FORBIDDEN_SUBSTRINGS: tuple[str, ...] = (
    "/dev/sda",
    "/dev/disk/by-id/ata-WDC",
    "14b0:0208",
    "mkfs",
    "wipefs",
    "dd ",
    "fdisk",
    "parted",
    "sfdisk",
    "blkdiscard",
    "hdparm",
    "nvme format",
)

SHELL_SEPARATORS: frozenset[str] = frozenset({"&&", "||", ";", "|", "|&"})
REDIRECT_TOKENS: frozenset[str] = frozenset({">", ">>", ">|", "&>", "&>>", "1>", "1>>", "2>", "2>>"})


def _is_within_root(candidate: Path, root: Path) -> bool:
    """Return True iff candidate resolves strictly inside or equal to root."""
    try:
        resolved_candidate = candidate.resolve(strict=False)
        resolved_root = root.resolve(strict=True)
    except OSError:
        return False
    return resolved_candidate == resolved_root or resolved_root in resolved_candidate.parents


def _classify_segment(tokens: list[str], repo_root: Path, cwd: Path) -> PolicyResult | None:
    """Classify a single pipeline segment (no top-level && / || / ;)."""
    if not tokens:
        return None

    has_write_redirect = False
    for idx, tok in enumerate(tokens):
        if tok in REDIRECT_TOKENS:
            has_write_redirect = True
            if idx + 1 >= len(tokens):
                return PolicyResult(Decision.DENY, "Incomplete output redirection target", " ".join(tokens))
            target_path = cwd / tokens[idx + 1]
            if not _is_within_root(target_path, repo_root):
                return PolicyResult(
                    Decision.DENY,
                    f"Write redirection outside repo root: {tokens[idx + 1]}",
                    " ".join(tokens),
                )
        else:
            for prefix in ("2>>", "1>>", ">>", "2>", "1>", ">&", ">"):
                if tok.startswith(prefix) and len(tok) > len(prefix):
                    has_write_redirect = True
                    raw_target = tok[len(prefix):]
                    if raw_target.isdigit():
                        continue
                    if not _is_within_root(cwd / raw_target, repo_root):
                        return PolicyResult(
                            Decision.DENY,
                            f"Inline write redirection outside repo root: {raw_target}",
                            " ".join(tokens),
                        )

    binary = os.path.basename(tokens[0])
    args = tokens[1:]

    if binary in {"sudo", "su", "doas"}:
        return PolicyResult(Decision.PROMPT, f"Privileged elevation requested ({binary})", " ".join(tokens))

    for arg in args:
        if arg.startswith("-"):
            continue
        if "/" in arg or arg in {".", ".."}:
            target = (cwd / arg).resolve(strict=False)
            if str(target).startswith("/dev/sda"):
                return PolicyResult(Decision.DENY, "Access to /dev/sda* is forbidden", " ".join(tokens))
            if has_write_redirect or binary in {"rm", "mv", "cp", "chmod", "chown", "ln", "mkdir", "touch", "tee", "install"}:
                if not _is_within_root(target, repo_root):
                    return PolicyResult(
                        Decision.DENY,
                        f"Path escapes repo root during mutating command: {arg}",
                        " ".join(tokens),
                    )

    if binary == "git":
        readonly_subcmds = {"status", "log", "diff", "show", "rev-parse", "branch", "ls-files"}
        subcmd = next((a for a in args if not a.startswith("-")), "")
        if not has_write_redirect and subcmd in readonly_subcmds and "--no-pager" not in args:
            return PolicyResult(Decision.ALLOW, f"Read-only git {subcmd}", " ".join(tokens))
        return PolicyResult(Decision.PROMPT, f"Git subcommand requires confirmation: {subcmd or 'unknown'}", " ".join(tokens))

    if binary in {"python", "python3", "bash", "sh", "zsh"} and "-c" in args:
        return PolicyResult(Decision.PROMPT, f"Inline code execution via {binary} -c", " ".join(tokens))

    if binary in {"curl", "wget", "nc", "ncat", "socat", "ssh", "scp", "rsync"}:
        return PolicyResult(Decision.PROMPT, f"Network/remote transfer command: {binary}", " ".join(tokens))

    if has_write_redirect or binary in PROMPT_BINARIES:
        return PolicyResult(Decision.PROMPT, f"Command requires operator approval: {binary}", " ".join(tokens))

    if binary in READONLY_BINARIES:
        return PolicyResult(Decision.ALLOW, f"Allowlisted read-only/test command: {binary}", " ".join(tokens))

    return PolicyResult(Decision.PROMPT, f"Unclassified binary (fail-closed prompt): {binary}", " ".join(tokens))


def evaluate_bash_command(
    command: str,
    repo_root: str | Path = "/home/ron/src/linum/hyper-tower-server",
    cwd: str | Path | None = None,
) -> PolicyResult:
    """Classify a `bash -c` command string into ALLOW, PROMPT, or DENY fail-closed."""
    root_path = Path(repo_root).resolve(strict=False)
    work_dir = Path(cwd).resolve(strict=False) if cwd is not None else root_path

    if not command or not command.strip():
        return PolicyResult(Decision.DENY, "Empty command string", "")

    if not _is_within_root(work_dir, root_path):
        return PolicyResult(Decision.DENY, f"Working directory outside repo root: {work_dir}", command.strip())

    lowered = command.lower()
    for bad in FORBIDDEN_SUBSTRINGS:
        if bad.lower() in lowered:
            return PolicyResult(Decision.DENY, f"Forbidden hardware/destructive token: {bad.strip()}", command.strip())

    if "$(" in command or "`" in command:
        return PolicyResult(
            Decision.PROMPT,
            "Command substitution requires explicit operator review",
            command.strip(),
        )

    try:
        lexer = shlex.shlex(command, posix=True, punctuation_chars=";|&<>")
        lexer.whitespace_split = True
        lexer.commenters = "#"
        tokens = list(lexer)
    except ValueError as exc:
        return PolicyResult(Decision.DENY, f"Malformed shell syntax (fail-closed): {exc}", command.strip())

    if not tokens:
        return PolicyResult(Decision.DENY, "No executable tokens after lexing", command.strip())

    segments: list[list[str]] = [[]]
    for tok in tokens:
        if tok in SHELL_SEPARATORS:
            if not segments[-1]:
                return PolicyResult(Decision.DENY, f"Empty command before operator '{tok}'", command.strip())
            segments.append([])
        else:
            segments[-1].append(tok)

    if not segments[-1]:
        return PolicyResult(Decision.DENY, "Trailing shell operator with no command", command.strip())

    highest: PolicyResult | None = None
    rank = {Decision.ALLOW: 0, Decision.PROMPT: 1, Decision.DENY: 2}

    for seg in segments:
        res = _classify_segment(seg, root_path, work_dir)
        if res is None:
            continue
        if res.decision == Decision.DENY:
            return res
        if highest is None or rank[res.decision] > rank[highest.decision]:
            highest = res

    return highest or PolicyResult(Decision.DENY, "No actionable command segment", command.strip())


@dataclass
class LoopBreaker:
    """Deterministic detector for exact duplicate tool calls and A -> B -> A -> B cycles."""

    history_limit: int = 16
    _hashes: deque[str] = field(default_factory=deque)

    def __post_init__(self) -> None:
        self._hashes = deque(maxlen=self.history_limit)

    @staticmethod
    def fingerprint(tool_name: str, payload: dict) -> str:
        canonical = json.dumps(
            {"tool": tool_name, "payload": payload},
            sort_keys=True,
            separators=(",", ":"),
            default=str,
        )
        return hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:16]

    def record_and_check(self, tool_name: str, payload: dict) -> dict | None:
        fp = self.fingerprint(tool_name, payload)
        self._hashes.append(fp)
        seq = list(self._hashes)

        if len(seq) >= 2 and seq[-1] == seq[-2]:
            return {
                "status": "HALTED",
                "loop_type": "EXACT_DUPLICATE",
                "fingerprint": fp,
                "window_size": len(seq),
                "action_required": "Inspect previous tool output before retrying identical call.",
            }

        if len(seq) >= 4:
            a1, b1, a2, b2 = seq[-4], seq[-3], seq[-2], seq[-1]
            if a1 != b1 and a1 == a2 and b1 == b2:
                return {
                    "status": "HALTED",
                    "loop_type": "OSCILLATION_ABAB",
                    "cycle": [a1, b1],
                    "window_size": len(seq),
                    "action_required": "Agent oscillated between two tool states; break cycle or change strategy.",
                }

        return None


def render_context_truth_bar(used_tokens: int, max_tokens: int, bar_width: int = 16) -> str:
    """Render a bounded CONTEXT indicator that never exceeds `bar_width`."""
    width = max(4, int(bar_width))
    safe_max = max(0, int(max_tokens))
    safe_used = max(0, min(int(used_tokens), safe_max if safe_max > 0 else 0))

    if safe_max <= 0:
        filled = 0
        ratio_text = f"{safe_used}/0"
    else:
        ratio = safe_used / safe_max
        filled = max(0, min(width, round(ratio * width)))
        used_k = f"{safe_used // 1000}k" if safe_used >= 1000 else str(safe_used)
        max_k = f"{safe_max // 1000}k" if safe_max >= 1000 else str(safe_max)
        ratio_text = f"{used_k}/{max_k}"

    gauge = ("█" * filled) + ("░" * (width - filled))
    return f"CTX [{gauge}] {ratio_text}"
