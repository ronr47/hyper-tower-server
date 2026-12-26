import unittest

from linum_agent.intent import IntentValidationError, compile_intent


class IntentCompilerTests(unittest.TestCase):
    def test_compile_and_deterministic_hash(self) -> None:
        c1 = compile_intent(
            "Fix parser",
            "Update linum_agent/review.py to reject malformed JSON.",
            acceptance_criteria=["Unit tests pass"],
        )
        c2 = compile_intent(
            "Fix parser",
            "Update linum_agent/review.py to reject malformed JSON.",
            explicit_scope=["linum_agent/review.py"],
            acceptance_criteria=["Unit tests pass"],
        )
        self.assertEqual(c1.scope_paths, ("linum_agent/review.py",))
        self.assertEqual(c1.contract_hash, c2.contract_hash)

    def test_rejects_traversal_and_restricted_paths(self) -> None:
        with self.assertRaises(IntentValidationError):
            compile_intent("Bad", "Touch ../etc/passwd", explicit_scope=["../etc/passwd"])
        with self.assertRaises(IntentValidationError):
            compile_intent("Bad", "Touch .env", explicit_scope=[".env.local"])
        with self.assertRaises(IntentValidationError):
            compile_intent("Bad", "Touch abs", explicit_scope=["/etc/hosts"])

    def test_rejects_invalid_bounds(self) -> None:
        with self.assertRaises(IntentValidationError):
            compile_intent("", "Valid prompt")
        with self.assertRaises(IntentValidationError):
            compile_intent("Title", "Valid prompt", max_repairs=10)
        with self.assertRaises(IntentValidationError):
            compile_intent("Title", "Valid prompt", max_tokens_per_call=8)


if __name__ == "__main__":
    unittest.main()
