"""linum-agent CLI: doctor | submit | run | recover | list | show | approve | reject |
verify-ledger | cockpit. Config: TOML (see linum_agent/linum_agent.example.toml)."""

from __future__ import annotations

import argparse
import json
import sys
import tomllib
from pathlib import Path
from typing import Any, Dict

from .config import AgentBudget, RoleModel, Settings, default_state_dir
from .intent import IntentValidationError
from .ledger import AuditLedger
from .models import AgentId


def load_settings(path: Path | None, repo: str | None) -> Settings:
    cfg: Dict[str, Any] = {}
    if path is not None:
        with path.open("rb") as fh:
            cfg = tomllib.load(fh)
    default = RoleModel(cfg.get("provider", "hyper-tower"), cfg.get("endpoint", "http://127.0.0.1:18080"),
                        cfg.get("model", "qwen3-8b"))
    roles = {AgentId(k): RoleModel(v.get("provider", default.provider), v.get("endpoint", default.endpoint),
                                   v.get("model", default.model_id))
             for k, v in (cfg.get("roles") or {}).items()}
    s = Settings(repo_root=Path(repo or cfg.get("repo") or Path(__file__).resolve().parent.parent),
                 state_dir=Path(cfg.get("state_dir") or default_state_dir()),
                 specsh_bin=Path(cfg["specsh_bin"]) if cfg.get("specsh_bin") else None,
                 default_model=default, role_models=roles,
                 build_cmd=cfg.get("build_cmd", ""), test_cmd=cfg.get("test_cmd", ""),
                 bench_cmd=cfg.get("bench_cmd", ""))
    if "budget" in cfg:
        s.budget = AgentBudget(**cfg["budget"])
    for key in ("max_repair_rounds", "request_timeout_s", "queue_wait_s", "max_queue", "exec_timeout_s"):
        if key in cfg:
            setattr(s, key, type(getattr(s, key))(cfg[key]))
    return s


def _session(eng: Any, args: argparse.Namespace) -> int:
    from .checkpoint import build_bundle, restore_bundle
    from .session import SessionError, export_session, import_session
    try:
        if args.action == "export":
            digest = export_session(build_bundle(eng, args.task or None), args.path)
            eng.ledger.append("session_exported", {"path": str(args.path), "integrity_hash": digest})
            print(f"SESSION_EXPORTED {args.path} integrity={digest}")
            return 0
        bundle = import_session(args.path)
        if args.action == "migrate":
            if not args.provider or not args.out:
                print("migrate needs --provider and --out", file=sys.stderr)
                return 2
            digest = export_session(bundle.migrate_provider(args.provider), args.out)
            print(f"SESSION_MIGRATED {args.out} provider={args.provider} integrity={digest}")
            return 0
        imported, skipped = restore_bundle(eng, bundle)
        print(json.dumps({"integrity_hash": bundle.integrity_hash, "provider_hint": bundle.provider_hint,
                          "imported": imported, "skipped": skipped,
                          "pending_operations": list(bundle.pending_operations)}, indent=2))
        return 0
    except SessionError as exc:
        print(f"SESSION_REJECTED: {exc}", file=sys.stderr)
        return 2


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="linum-agent", description="LINUM SOVEREIGN AGENT")
    ap.add_argument("--config", type=Path)
    ap.add_argument("--repo")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("doctor")
    p = sub.add_parser("submit")
    p.add_argument("--title", required=True)
    p.add_argument("--prompt", required=True)
    p.add_argument("--scope", default="", help="comma-separated repo-relative paths (default: inferred from "
                                                 "paths named in --prompt that exist in the repo)")
    p.add_argument("--criteria", action="append", default=[], help="acceptance criterion (repeatable)")
    p.add_argument("--max-repairs", type=int)
    p.add_argument("--max-tokens", type=int, help="cap every agent call (16..4096); default: role budgets")
    for name in ("run", "show"):
        sub.add_parser(name).add_argument("task_id")
    sub.add_parser("recover")
    sub.add_parser("list")
    p = sub.add_parser("approve")
    p.add_argument("task_id")
    p.add_argument("--candidate", required=True)
    p.add_argument("--operator", required=True)
    p = sub.add_parser("reject")
    p.add_argument("task_id")
    p.add_argument("--operator", required=True)
    sub.add_parser("verify-ledger")
    p = sub.add_parser("session", help="L14 portable session: export | import | migrate")
    p.add_argument("action", choices=["export", "import", "migrate"])
    p.add_argument("path", type=Path, help="bundle file (export: destination; import/migrate: source)")
    p.add_argument("--task", action="append", default=[], help="export only these task ids (repeatable)")
    p.add_argument("--provider", help="migrate: new provider hint, e.g. ollama:qwen3-8b@http://127.0.0.1:11434")
    p.add_argument("--out", type=Path, help="migrate: destination bundle")
    p = sub.add_parser("cockpit")
    p.add_argument("--headless", action="store_true", help="print every F1-F8 pane as text and exit")
    args = ap.parse_args(argv)

    from .engine import SovereignEngine
    eng = SovereignEngine(load_settings(args.config, args.repo))
    if args.cmd == "doctor":
        failures = eng.admit_models()
        exec_ok = eng.specsh.supports_exec()
        probe = eng.specsh.exec("doctor-probe", eng.settings.staging_dir, "true", 30.0) if exec_ok else None
        report = {"repo": str(eng.settings.repo_root), "state_dir": str(eng.settings.state_dir),
                  "admission_failures": failures, "slots": eng.gate.slots if eng.gate else None,
                  "specsh": str(eng.specsh.binary), "specsh_exec_supported": exec_ok,
                  "sandbox_ok": bool(probe and probe.sandbox_ok),
                  "sandbox_detail": (probe.stderr.strip().splitlines() or [""])[0] if probe else "n/a",
                  "build_cmd": eng.settings.build_cmd or None, "test_cmd": eng.settings.test_cmd or None}
        if probe is not None and probe.sandbox_ok:
            eng.specsh.discard("doctor-probe")
        print(json.dumps(report, indent=2))
        return 0 if not failures and report["sandbox_ok"] else 3
    if args.cmd == "submit":
        try:
            t = eng.create_task(args.title, args.prompt, [s.strip() for s in args.scope.split(",") if s.strip()],
                                args.criteria, args.max_repairs, args.max_tokens)
        except IntentValidationError as exc:
            print(f"INTENT_REJECTED: {exc}", file=sys.stderr)
            return 2
        print(json.dumps({"task_id": t.task_id, "contract": t.intent}, indent=2))
        return 0
    if args.cmd == "run":
        t = eng.run(args.task_id)
        print(f"{t.task_id} {t.state.value} {t.blocked_reason}")
        return 0 if t.state.value == "AWAITING_OPERATOR_APPROVAL" else 4
    if args.cmd == "recover":
        print("\n".join(eng.recover()) or "nothing to recover")
        return 0
    if args.cmd == "list":
        for tid in eng.store.list_ids():
            t = eng.store.load(tid)
            print(f"{t.task_id} {t.state.value:26} {t.title}")
        return 0
    if args.cmd == "show":
        print(eng.store.path_for(args.task_id).read_text(encoding="utf-8"))
        return 0
    if args.cmd == "approve":
        t = eng.approve(args.task_id, args.operator, args.candidate)
        print(f"{t.task_id} {t.state.value} {t.blocked_reason}")
        return 0 if t.state.value == "COMMITTED" else 5
    if args.cmd == "reject":
        t = eng.reject(args.task_id, args.operator)
        print(f"{t.task_id} {t.state.value} rollback_verified={t.rollback_verified}")
        return 0 if t.rollback_verified else 6
    if args.cmd == "session":
        return _session(eng, args)
    if args.cmd == "verify-ledger":
        ok, n, err = AuditLedger.verify(eng.settings.ledger_path)
        print(f"LEDGER_VERIFY ok={ok} entries={n} err={err}")
        return 0 if ok else 1
    from .cockpit import headless, launch
    if args.headless:
        print(headless(eng))
        return 0
    launch(eng)
    return 0


if __name__ == "__main__":
    sys.exit(main())
