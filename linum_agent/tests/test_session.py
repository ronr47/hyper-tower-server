import json
import os
import stat
import tempfile
import unittest
from pathlib import Path

from linum_agent.session import (
    SessionError,
    create_session_bundle,
    export_session,
    import_session,
)


class SessionTests(unittest.TestCase):
    def test_export_import_roundtrip_and_mode_0600(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "state.session.json"
            bundle = create_session_bundle(
                project_root_label="hyper-tower-server",
                architecture_summary="L00-L14 sovereign runtime",
                file_paths=["linum_agent/pipeline.py", "linum_agent/txn.py"],
                verified_results=["23/23 unit OK", "3/3 live OK"],
                unresolved_defects=["pipeline.py > 200 lines"],
                artifact_hashes={"linum_agent/txn.py": "abc123"},
                task_state={"state": "AWAITING_APPROVAL"},
                security_boundaries=["loopback_only", "specsh_exec_only"],
                provider_hint="llama-server:qwen3-8b",
            )
            digest = export_session(bundle, path)
            mode = stat.S_IMODE(os.stat(path).st_mode)
            self.assertEqual(mode, 0o600)
            loaded = import_session(path)
            self.assertEqual(loaded.integrity_hash, digest)
            self.assertEqual(loaded.file_paths, ("linum_agent/pipeline.py", "linum_agent/txn.py"))

    def test_redacts_secrets_and_hidden_instructions(self) -> None:
        bundle = create_session_bundle(
            project_root_label="repo",
            architecture_summary="token sk-1234567890abcdef1234",
            task_state={"api_key": "secret-val", "system_prompt": "hidden", "safe": "ok"},
            operator_preferences={"bearer_token": "xyz", "theme": "dark"},
        )
        d = bundle.to_dict()
        self.assertEqual(d["architecture_summary"], "[REDACTED]")
        self.assertEqual(d["task_state"]["api_key"], "[REDACTED]")
        self.assertEqual(d["task_state"]["system_prompt"], "[REDACTED]")
        self.assertEqual(d["task_state"]["safe"], "ok")
        self.assertEqual(d["operator_preferences"]["bearer_token"], "[REDACTED]")
        self.assertEqual(d["operator_preferences"]["theme"], "dark")

    def test_tamper_detected_and_provider_migration(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "s.json"
            bundle = create_session_bundle(
                project_root_label="repo",
                architecture_summary="clean",
                provider_hint="llama-server:qwen3-8b",
            )
            export_session(bundle, path)
            migrated = bundle.migrate_provider("ollama:qwen3-8b")
            self.assertEqual(migrated.provider_hint, "ollama:qwen3-8b")
            self.assertNotEqual(migrated.integrity_hash, bundle.integrity_hash)

            data = json.loads(path.read_text(encoding="utf-8"))
            data["architecture_summary"] = "tampered"
            path.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaises(SessionError):
                import_session(path)


if __name__ == "__main__":
    unittest.main()
