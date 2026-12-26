import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.bimodule import evaluate_bimodule_obstruction
from cotangent_exotica.terms import RelationSpec


def test_char2_syzygy_free_cycle_obstruction():
    spec = RelationSpec(
        prime=2,
        generators=3,
        relations=((0, 1), (1, 0), (1, 2)),
        nilpotency=3,
    )
    res = evaluate_bimodule_obstruction(spec)
    assert res.locked_cycles == 1
    assert res.char2_syzygy_blocked is True


def test_T02_certificate_verifier_exits_zero():
    verifier = ROOT / "certs" / "T-02" / "verify.py"
    proc = subprocess.run(
        [sys.executable, str(verifier)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"stdout={proc.stdout!r} stderr={proc.stderr!r}"


def test_oracle_cli_bimodule_flag():
    cli = ROOT / "instrument" / "cli.py"
    payload = '{"prime":2,"generators":3,"relations":[[0,1],[1,0],[1,2]],"nilpotency":3}'
    env = {"PYTHONPATH": f"{ROOT / 'src'}:{ROOT}", "PATH": "/usr/bin:/bin"}
    proc = subprocess.run(
        [sys.executable, str(cli), "--bimodule", "--input-json", payload],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert proc.returncode == 0, f"stdout={proc.stdout!r} stderr={proc.stderr!r}"
    data = json.loads(proc.stdout)
    assert data["bimod_obs_mod_p"] == 1
    assert data["char2_syzygy_blocked"] is True
