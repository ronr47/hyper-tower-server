import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.evaluator import evaluate_obstruction
from cotangent_exotica.terms import RelationSpec


def main() -> None:
    spec = RelationSpec(prime=5, generators=5, relations=((0, 4), (4, 0), (1, 2), (2, 1)), nilpotency=2)
    t0 = time.perf_counter()
    for _ in range(1000):
        evaluate_obstruction(spec)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    print(f"1000 evaluations: {dt_ms:.3f} ms (interval_bound=[0, +inf))")


if __name__ == "__main__":
    main()
