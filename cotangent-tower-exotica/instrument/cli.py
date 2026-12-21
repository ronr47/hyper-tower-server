import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from instrument.obstruction_oracle import run_oracle  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description="Run T-01/T-02 obstruction oracle")
    parser.add_argument("--input-json", required=True, help="JSON payload")
    parser.add_argument(
        "--bimodule",
        action="store_true",
        help="Include double-category bimodule obstruction fields in JSON output",
    )
    args = parser.parse_args()
    payload = json.loads(args.input_json)
    result = run_oracle(payload, include_bimodule=args.bimodule)
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
