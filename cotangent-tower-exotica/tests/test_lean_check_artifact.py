from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_lean_check_artifact_records_toolchain_status():
    artifact = ROOT / "artifacts" / "20261221_lean_check.log"
    assert artifact.is_file(), f"missing artifact: {artifact}"
    content = artifact.read_text(encoding="utf-8")
    assert "status=" in content
    assert "tool=lean/lake" in content
    assert "target=proofs/lean/Exotica.lean" in content
