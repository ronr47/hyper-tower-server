"""Prompt builders. Repository text and tool output are wrapped as untrusted <data>."""

from __future__ import annotations

from typing import Any, Dict, List, Optional

MAX_EXCERPT = 6000  # chars per file excerpt (~1.5k tokens; prompt eval measured ~25 tok/s)
MAX_OUTPUT_TAIL = 1500


def data(label: str, text: str, limit: int = MAX_EXCERPT) -> str:
    body = text if len(text) <= limit else text[:limit] + f"\n...[truncated {len(text) - limit} chars]"
    body = body.replace("</data>", "<\\/data>")
    return f'<data name="{label}">\n{body}\n</data>'


def tail(text: str, limit: int = MAX_OUTPUT_TAIL) -> str:
    return text if len(text) <= limit else "...[earlier output omitted]\n" + text[-limit:]


def files_block(files: Dict[str, Optional[str]]) -> str:
    return "\n".join(data(rel, content if content is not None else "[file does not exist yet]")
                     for rel, content in sorted(files.items()))


def requirement(task: Any) -> str:
    """The operator requirement plus the compiled contract's acceptance criteria (operator-authored)."""
    crit = (task.intent or {}).get("acceptance_criteria") or []
    lines = "".join(f"\n  - {c}" for c in crit)
    return f"{task.prompt}\nACCEPTANCE CRITERIA:{lines}" if lines else task.prompt


def plan_prompt(title: str, prompt: str, scope: List[str], listing: str, files: Dict[str, Optional[str]]) -> str:
    return (f"TASK: {title}\nREQUIREMENT: {prompt}\nWRITABLE SCOPE: {scope}\n"
            f"{data('file_listing', listing, 2000)}\n{files_block(files)}\n"
            'Return {"plan": "<design>", "steps": ["..."], "interfaces": ["..."], "risks": ["..."]}.')


def implement_prompt(title: str, prompt: str, plan: str, files: Dict[str, Optional[str]],
                     objections: List[str]) -> str:
    obj = "\n".join(f"- {o[:600]}" for o in objections) or "none"
    return (f"TASK: {title}\nREQUIREMENT: {prompt}\n{data('approved_plan', plan, 3000)}\n"
            f"{files_block(files)}\nOBJECTIONS FROM THE PREVIOUS ROUND (fix all):\n{obj}\n"
            "Write only files listed above. Give each file's COMPLETE new content, no placeholders.\n"
            'Return {"summary": "<what changed>", "files": [{"path": "<repo-relative>", "content": "<full text>"}]}.')


def review_prompt(role_focus: str, title: str, prompt: str, diff: str, evidence: Dict[str, str]) -> str:
    ev = "\n".join(data(k, tail(v)) for k, v in evidence.items())
    return (f"TASK UNDER REVIEW: {title}\nREQUIREMENT: {prompt}\nYOUR FOCUS: {role_focus}\n"
            f"{data('candidate_diff', diff, 8000)}\n{ev}\n"
            "PASS only if the evidence supports the candidate. VETO for a verified defect. "
            "BLOCK if evidence is missing or inconsistent.\n"
            'Return {"verdict": "PASS|VETO|BLOCK", "objections": ["..."], "evidence": ["what you checked"]}.')


def assess_prompt(title: str, prompt: str, plan: str, diff: str, verdicts: List[str],
                  evidence: Dict[str, str]) -> str:
    ev = "\n".join(data(k, tail(v)) for k, v in evidence.items())
    return (f"FINAL ASSESSMENT: {title}\nREQUIREMENT: {prompt}\n{data('plan', plan, 2000)}\n"
            f"{data('candidate_diff', diff, 6000)}\nREVIEW VERDICTS: {verdicts}\n{ev}\n"
            "Judge independently whether the requirement is met by observed evidence.\n"
            'Return {"verdict": "PASS|VETO|BLOCK", "objections": ["..."], "evidence": ["..."]}.')


ROLE_FOCUS = {
    "A01_ARCHITECT": "consistency with the plan, interfaces and dependencies",
    "A03_COMPILER": "build/test exit codes and diagnostics exactly as observed",
    "A04_AUDITOR": "security boundaries, unsafe operations, secret exposure, defects",
    "A05_MATHEMATICIAN": "invariants, arithmetic bounds, state transitions, concurrency",
    "A06_ASSESSOR": "whether the requirement is actually satisfied",
    "A02_ENGINEER": "implementation quality and completeness",
}
