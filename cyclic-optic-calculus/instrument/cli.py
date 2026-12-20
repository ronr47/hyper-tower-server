"""CLI entrypoint for `optic_norm`."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

from .optic_norm import analyze_json_str


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Normalize cyclic optics and check non-interference.")
    parser.add_argument("input_json", help="Path to JSON diagram specification (or '-' for stdin)")
    parser.add_argument("--horizon", type=int, default=2, help="Cycle horizon bound K (default: 2)")
    args = parser.parse_args(argv)

    if args.input_json == "-":
        raw = sys.stdin.read()
    else:
        raw = Path(args.input_json).read_text(encoding="utf-8")

    out = analyze_json_str(raw, horizon=args.horizon)
    sys.stdout.write(out + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
