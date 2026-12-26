import tempfile
import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from payments import PaymentLedger, UnverifiedPaymentError


class TestPaymentLedger(unittest.TestCase):
    def test_rejects_unverified_and_duplicate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ledger = PaymentLedger(Path(tmp) / "events.jsonl", expected_currency="PGK")

            # Must reject unverified screenshot / customer-supplied ref
            with self.assertRaises(UnverifiedPaymentError):
                ledger.record_verified_payment(
                    "REF-001", 15000, "PGK", "bsp",
                    webhook_verified=False, settlement_confirmed=False,
                )

            # Must accept verified PGK settlement
            ev = ledger.record_verified_payment(
                "REF-001", 15000, "PGK", "bsp",
                webhook_verified=True, settlement_confirmed=True,
            )
            self.assertTrue(ev.verified_settlement)

            # Must reject duplicate transaction_ref (idempotency guard)
            with self.assertRaises(UnverifiedPaymentError):
                ledger.record_verified_payment(
                    "REF-001", 15000, "PGK", "bsp",
                    webhook_verified=True, settlement_confirmed=True,
                )

            # Must reject wrong currency
            with self.assertRaises(UnverifiedPaymentError):
                ledger.record_verified_payment(
                    "REF-002", 5000, "USD", "kina_bank",
                    webhook_verified=True, settlement_confirmed=True,
                )


if __name__ == "__main__":
    unittest.main()
