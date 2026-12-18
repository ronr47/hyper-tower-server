# Portcullis

A firewall and flight recorder for AI agents. It sits between an agent and its MCP tool
servers, decides what each tool call may do, and keeps a tamper-evident record. One
self-hosted binary: no account, no cloud service, no telemetry.

*Portcullis is a working name. No trademark search has been done.*

| Problem | What Portcullis does |
|---|---|
| Agents take actions nobody authorised | Refuses every tool without a rule; checks paths, hosts and patterns |
| Credentials leak through prompts and tools | Blocks known key formats in arguments, redacts them in results |
| Poisoned or silently changed tools | Pins each tool definition by hash; quarantines changes and suspicious text |
| Prompt injection steals data | Once a session has read untrusted content **and** private data, sending out needs a human |
| Stuck agents and runaway spend | Limits calls per session and minute, repeats, and cost |
| "What did the agent do?" | Writes an HMAC-chained log entry to disk before each call is forwarded |

It does not address hallucination, bias, deepfakes, copyright or model quality.

## Try it

```sh
cargo build --release
python3 examples/demo.py                        # six attacks, with and without Portcullis
```

## Use it

```sh
portcullis init                                 # writes portcullis.toml; edit the rules
portcullis check --policy portcullis.toml
```

In the agent's MCP configuration, put Portcullis in front of the real server command:

```json
{"mcpServers": {"files": {
  "command": "/usr/local/bin/portcullis",
  "args": ["run", "--policy", "/etc/portcullis.toml", "--name", "files", "--",
           "the-original-command", "its-arguments"]
}}}
```

| Command | Purpose |
|---|---|
| `portcullis tools`, `trust SERVER TOOL` | Review quarantined tool definitions |
| `portcullis pending`, `approve ID` | Approve one exact call, once |
| `portcullis verify`, `report` | Check and summarise the audit log |

The policy format is documented in [starter_policy.toml](starter_policy.toml). Other MCP
methods that return content, such as `resources/read`, are refused unless a rule names them
(`tool = "method:resources/read"`). `*` never matches them.

Servers started by the same agent process share one session, so data-flow tracking works
across them. If a wrapper script starts each server, pass the same `--session ID` to all.

## Security model

Fails closed: if policy, state or the audit log cannot be read or written, the call is refused.

**Run the agent as a different OS user from the one that owns Portcullis's state.** An agent
with an unrestricted shell under the same user can edit the policy, read the log key, or fake
a terminal to approve its own calls. Portcullis cannot prevent that from inside one account.

Known limits:

- It sees only traffic that goes through it. Tools built into the agent are not covered.
- Transport is stdio only. Remote HTTP MCP servers are not supported yet. Unix only.
- Data-flow protection depends on correct `reads_*` and `sends_out` flags in the policy.
- Secret detection matches known formats. Encoded or split secrets get through.
- Injection detection is a heuristic. Rely on rules and data-flow tracking instead.
- A path could be swapped for a symlink between the check and the server opening it.
- Anyone holding the log key can forge the log. `verify` alone does not notice removed
  newest records; store the printed head elsewhere and pass it to `--head`.
- Limits are counted per server process, not across servers.
- Approval binds to the arguments, so a multi-step call may need approving at each step.

## Recovery

- **Crash during a log write:** the partial record was never acted on. The next write removes
  it and records its size and hash.
- **Log altered or key missing:** calls are refused. Move the state directory aside as evidence
  and start again; tools are then pinned afresh.

## Measured cost

Measured 2026-12-18 on one Linux laptop (ext4) with the official MCP TypeScript SDK client
(1.32.2) and `@modelcontextprotocol/server-filesystem` (2.4.3): 1,000 `read_text_file` calls
after 100 warm-up calls.

| | p50 | p90 | p99 |
|---|---|---|---|
| Direct | 0.20 ms | 0.55 ms | 1.04 ms |
| Through Portcullis | 15.1 ms | 21.0 ms | 30.4 ms |

Each call writes two audit records and waits for the disk to confirm both. That is the
probable cause, but it has not been profiled. Model calls usually take seconds, so this is
small next to them, but a chatty agent will notice it.

## Tests

```sh
cargo test
cargo build --release && python3 tests/e2e.py && python3 tests/integration.py
```
