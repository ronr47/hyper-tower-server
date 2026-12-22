"""Error taxonomy for cotangent_exotica."""

from __future__ import annotations


class SyzygyError(Exception):
    """Base error for non-Noetherian syzygy calculus."""


class InvalidTermError(SyzygyError):
    """Raised when a term contains invalid indices, negative depths, or bad types."""


class BudgetExceededError(SyzygyError):
    """Raised when rewrite or expansion exceeds configured step/depth/index bounds."""


class ValidationError(SyzygyError):
    """Raised when specification parameters or indices violate domain invariants."""
