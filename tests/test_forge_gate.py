from pathlib import Path

from tools.forge_gate import (
    Decision,
    LoopBreaker,
    evaluate_bash_command,
    render_context_truth_bar,
)


def test_denies_write_outside_repo_root(tmp_path: Path) -> None:
    repo_root = tmp_path / "hyper-tower-server"
    repo_root.mkdir()
    res = evaluate_bash_command("echo pwned > /etc/cron.d/backdoor", repo_root=repo_root)
    assert res.decision == Decision.DENY
    assert "outside repo root" in res.reason


def test_denies_any_sda_touch(tmp_path: Path) -> None:
    repo_root = tmp_path / "hyper-tower-server"
    repo_root.mkdir()
    for cmd in (
        "dd if=/dev/zero of=/dev/sda bs=4M",
        "lsblk /dev/sda1",
        "wipefs -a /dev/sda",
    ):
        res = evaluate_bash_command(cmd, repo_root=repo_root)
        assert res.decision == Decision.DENY


def test_prompts_on_unapproved_sudo(tmp_path: Path) -> None:
    repo_root = tmp_path / "hyper-tower-server"
    repo_root.mkdir()
    res = evaluate_bash_command("sudo systemctl restart ufw", repo_root=repo_root)
    assert res.decision == Decision.PROMPT


def test_loop_breaker_halts_abab_oscillation() -> None:
    breaker = LoopBreaker(history_limit=16)
    assert breaker.record_and_check("bash", {"cmd": "pytest -q"}) is None
    assert breaker.record_and_check("edit", {"file": "a.py"}) is None
    assert breaker.record_and_check("bash", {"cmd": "pytest -q"}) is None
    diag = breaker.record_and_check("edit", {"file": "a.py"})
    assert diag is not None
    assert diag["status"] == "HALTED"
    assert diag["loop_type"] == "OSCILLATION_ABAB"


def test_context_bar_clamps_overflow_and_zero_max() -> None:
    bar = render_context_truth_bar(used_tokens=999_000, max_tokens=128_000, bar_width=10)
    assert "[██████████]" in bar
    assert "128k/128k" in bar

    zero_bar = render_context_truth_bar(used_tokens=500, max_tokens=0, bar_width=10)
    assert "[░░░░░░░░░░]" in zero_bar
