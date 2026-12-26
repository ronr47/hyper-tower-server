"""L04 context and token-budget manager.

A request is admitted only if prompt_tokens + completion budget fits the server's per-slot context
with a safety margin. Prompt tokens are counted exactly by the server's own template + tokenizer when
the provider exposes them; otherwise the check is skipped and recorded as unverified (never guessed).
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Optional

SAFETY_MARGIN = 64
MIN_COMPLETION = 64


class BudgetError(RuntimeError):
    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code


@dataclass(frozen=True)
class BudgetDecision:
    max_tokens: int
    prompt_tokens: Optional[int]
    context_capacity: Optional[int]
    verified: bool
    note: str


def fit(requested: int, prompt_tokens: Optional[int], context_capacity: Optional[int],
        margin: int = SAFETY_MARGIN, min_completion: int = MIN_COMPLETION) -> BudgetDecision:
    if requested <= 0:
        raise BudgetError("INVALID_BUDGET", f"requested max_tokens={requested}")
    if prompt_tokens is None or context_capacity is None:
        return BudgetDecision(requested, prompt_tokens, context_capacity, False,
                              "unverified: prompt token count or context capacity not reported")
    available = context_capacity - prompt_tokens - margin
    if available < min_completion:
        raise BudgetError("CONTEXT_OVERFLOW", f"prompt={prompt_tokens} ctx={context_capacity} margin={margin} "
                                              f"leaves {available} < {min_completion} completion tokens")
    granted = min(requested, available)
    note = "fits" if granted == requested else f"reduced from {requested} to fit context"
    return BudgetDecision(granted, prompt_tokens, context_capacity, True, note)
