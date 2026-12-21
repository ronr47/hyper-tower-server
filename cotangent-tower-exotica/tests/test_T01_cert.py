import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def test_T01_certificate_verifier_exits_zero():
    verifier = ROOT / "certs" / "T-01" / "verify.py"
    proc = subprocess.run(
        [sys.executable, str(verifier)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"stdout={proc.stdout!r} stderr={proc.stderr!r}"
