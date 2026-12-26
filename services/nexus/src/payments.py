"""Immutable, fail-closed payment reconciliation core for Nexus Automator."""
from __future__ import annotations

import hashlib
import hmac
import json
from dataclasses import dataclass, asdict
from datetime import datetime, timezone
from pathlib import Path


class UnverifiedPaymentError(ValueError):
    """Raised when a payment lacks cryptographic/provider settlement verification."""


@dataclass(frozen=True)
class PaymentEvent:
    transaction_ref: str
    amount_toea: int  # 1 PGK = 100 toea (integer math avoids float errors)
    currency: str
    provider: str
    verified_settlement: bool
    timestamp_utc: str
    prev_hash: str
    event_hash: str


class PaymentLedger:
    def __init__(self, ledger_path: Path, expected_currency: str = "PGK") -> None:
        self.ledger_path = ledger_path
        self.expected_currency = expected_currency
        self.ledger_path.parent.mkdir(parents=True, exist_ok=True)

    @staticmethod
    def verify_hmac_signature(payload: bytes, signature_hex: str, secret: str) -> bool:
        if not secret or not signature_hex:
            return False
        expected = hmac.new(secret.encode("utf-8"), payload, hashlib.sha256).hexdigest()
        return hmac.compare_digest(expected, signature_hex)

    def _last_hash_and_refs(self) -> tuple[str, set[str]]:
        if not self.ledger_path.exists():
            return "0" * 64, set()
        last_hash = "0" * 64
        refs: set[str] = set()
        with self.ledger_path.open("r", encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                rec = json.loads(line)
                last_hash = rec["event_hash"]
                refs.add(rec["transaction_ref"])
        return last_hash, refs

    def record_verified_payment(
        self,
        transaction_ref: str,
        amount_toea: int,
        currency: str,
        provider: str,
        webhook_verified: bool,
        settlement_confirmed: bool,
    ) -> PaymentEvent:
        if not webhook_verified or not settlement_confirmed:
            raise UnverifiedPaymentError(
                "Payment rejected: both webhook verification and settlement confirmation are required."
            )
        if currency != self.expected_currency:
            raise UnverifiedPaymentError(
                f"Currency mismatch: expected {self.expected_currency}, got {currency}"
            )
        if amount_toea <= 0:
            raise UnverifiedPaymentError("Amount must be positive integer toea.")

        prev_hash, seen_refs = self._last_hash_and_refs()
        if transaction_ref in seen_refs:
            raise UnverifiedPaymentError(f"Duplicate transaction_ref: {transaction_ref}")

        ts = datetime.now(timezone.utc).isoformat()
        material = f"{transaction_ref}|{amount_toea}|{currency}|{provider}|{ts}|{prev_hash}"
        event_hash = hashlib.sha256(material.encode("utf-8")).hexdigest()

        event = PaymentEvent(
            transaction_ref=transaction_ref,
            amount_toea=amount_toea,
            currency=currency,
            provider=provider,
            verified_settlement=True,
            timestamp_utc=ts,
            prev_hash=prev_hash,
            event_hash=event_hash,
        )
        with self.ledger_path.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(asdict(event)) + "\n")
        return event
