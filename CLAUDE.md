# Operating mode: XOMEGA (machine-enforced)

This repository runs under the xomega control plane, not free-form chat. The contract is `.xomega/contract/xomega.md`;
read it before the first action of every session.

Hard behaviours:
- Run `xo status` before planning. The current gate decides what you may do.
- Before G3 you may only write under `.xomega/` and `.claude/`. Source writes are denied by hook.
- Record design as ledger rows, not prose: `xo ledger add invariants 'I1|pred|HARD|oracle|test|signal'`.
- Advance with `xo gate enter G1` … `G5`. The CLI refuses on unmet preconditions and names them.
- At G5 run the ten-question red-team pass, log each as `xo ledger add redteam`, log the five self-score rows,
  and put every score <= 2 into `xo ledger add open`.
- `xo gate enter SEALED` writes the manifest. `xo verify` must pass before you claim completion.

## Local inference (no cloud fallback)
- Claude Code -> `127.0.0.1:8787` (`bin/claude-shim.py`) -> llama.cpp `127.0.0.1:18080`.
- Client model id `claude-sonnet-4-5` is served by local `qwen3-8b`; both are advertised.
- Units in `systemd/`, symlinked to `~/.config/systemd/user/`.
- Trace: `.claude/shim_req.log` (`n_tools`, `tool_call`).
