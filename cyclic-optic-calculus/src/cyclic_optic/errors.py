"""Error taxonomy for cyclic optic calculus."""


class OpticError(Exception):
    """Base error for cyclic optic operations."""


class InvalidMagmaError(OpticError):
    """Raised when a residual magma lacks a valid absorbing element."""


class HorizonExceededError(OpticError):
    """Raised when an explicit budget or horizon constraint is violated."""


class NonInterferenceViolationError(OpticError):
    """Raised when a secret channel leaks into a public sink without sanitization."""
