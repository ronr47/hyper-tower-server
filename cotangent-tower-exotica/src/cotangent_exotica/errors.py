class ValidationError(ValueError):
    """Raised when input algebra parameters violate domain bounds."""


class ObstructionError(RuntimeError):
    """Raised when a non-liftable obstruction witness is encountered."""
