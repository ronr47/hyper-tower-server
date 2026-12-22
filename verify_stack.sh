#!/bin/sh
set -eu

cd /home/ron/src/linum/hyper-tower-server
python3 -m py_compile cotangent-tower-exotica/src/cotangent_exotica/*.py cotangent-tower-exotica/instrument/*.py
PYTHONPATH=cotangent-tower-exotica/src:cotangent-tower-exotica python3 - <<'PY'
from cotangent_exotica import RelationSpec, Syz, canonicalize, canonical_digest
from instrument.syzygy_instrument import analyze_term

spec = RelationSpec(prime=5, generators=3, relations=((2, 1), (1, 2), (0, 1)), nilpotency=2)
c = canonicalize(spec)
d = canonical_digest(spec)
assert c == (5, 3, 2, ((0, 1), (1, 2), (2, 1))), c
assert len(d) == 64

rep = analyze_term(Syz(0, 1))
assert rep.verdict in ("OK", "RISK", "UNCHECKABLE")
print("OK:", c, d[:16], rep.verdict)
PY

export PATH="$HOME/.elan/bin:$PATH"
command -v lake lean elan || true
if command -v lean >/dev/null 2>&1; then
    lean cotangent-tower-exotica/proofs/lean/SyzygyDefect.lean
fi
