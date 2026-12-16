# `ht ai` — design patterns

Status labels follow the repository convention: `TESTED` means a test in this crate pins the
property; nothing here is `PROVED` in the formal sense. Each property rests on one small
check in `src/ai.rs`, named below, so it can be audited by reading that check.

```
PATTERN  1 — LITERAL LOOPBACK & POST-CONNECT PEER GUARD                         [TESTED]
  CONTEXT     : Every socket `ht ai` opens (doctor and asking; serve binds llama-server
                to the same address; bench opens none)
  FORCES      : Prompts and piped files must never leave the host; names resolve through
                /etc/hosts and DNS, which can be redirected; scripts need to tell a bad
                setting (exit 2) from a failed backend (exit 1)
  RESOLUTION  : `parse_loopback` accepts only a literal ip:port with `ip.is_loopback()`
                (127.0.0.0/8, ::1) and a non-zero port; `localhost`, 0.0.0.0, [::], LAN and
                v4-mapped addresses are refused with exit 2 before any socket exists.
                `http` re-checks `peer_addr()` after connecting. Default port 18080, because
                8080 and 8081 are held by other programs on this workstation.
  CHECK       : `parse_loopback`, and the `peer_addr()` match in `http`
  WITNESS     : unit `only_literal_loopback_hosts_are_accepted`; integration
                `nothing_is_sent_to_a_non_loopback_host` (192.168.1.1:8081, localhost,
                0.0.0.0 → exit 2, `ht: ai:` prefix); `doctor_knows_llama_cpp_from_an_impostor`
  COST        : One parse and one getpeername per connection; `localhost` must be written
                as 127.0.0.1
  RELATION    : Gates patterns 2 and 3

PATTERN  2 — EXPLICIT BACKEND CONTRACT & DETERMINISTIC DEFAULTS                  [TESTED]
  CONTEXT     : Two backends (llamacpp default, ollama), scripted use
  FORCES      : The same command must not quietly come from a different model; GPU
                floating point is not bit-identical across kernels or batch sizes
  RESOLUTION  : temperature 0, seed 42, stream false, Qwen3 thinking off (`--think` opts
                in). A failed backend ends the command with exit 1 and a hint; there is no
                code path from one backend's error to the other backend. Unknown options are
                refused rather than folded into the prompt. Determinism is claimed for one
                model + llama.cpp build + device, not across them.
  CHECK       : `AiConfig::default`, `request_body`, the single `json_reply` call in
                `run_inference`, the `flag if flag.starts_with('-')` arm of `parse_args`
  WITNESS     : `request_bodies_are_valid_json_with_sampling_pinned`,
                `unknown_options_are_refused_not_prompted`, `server_errors_exit_1_with_the_reason`,
                `a_hung_server_hits_the_timeout`; live (ignored by default)
                `live_llama_server_answers_deterministically` asks twice with one seed and
                compares
  COST        : One extra flag (`--backend ollama`) when llama-server is down
  RELATION    : Uses pattern 1's address; doctor (pattern 3) reports which backend answered

PATTERN  3 — KERNEL FDINFO GPU RESIDENCY                                         [TESTED]
  CONTEXT     : Is llama-server really on the Intel Arc 130V/140V? Its HTTP API does not say
  FORCES      : Evidence over inference; drm-total-cycles-* are counters, not memory
  RESOLUTION  : Find the listening process from /proc/net/tcp{,6} (state 0A) and its socket
                inode in /proc/*/fd; read its -ngl from /proc/PID/cmdline; sum
                drm-total-{system,gtt,stolen,vramN} from /proc/PID/fdinfo/*, normalising
                KiB/MiB/GiB. File descriptors are shared by all threads, so per-task
                fdinfo adds nothing. The benchmark samples the same keys every 0.2 s and keeps
                the maximum; CPU runs use `-dev none -ngl 0`, since -ngl 0 alone still offloads
                large batches.
  CHECK       : `listening_inode`, `gpu_layers_arg`, `drm_text_kib`; `sample_gpu` in
                bench/llm_bench.sh
  WITNESS     : unit `proc_parsing_finds_listeners_layers_and_gpu_memory` (cycle counters
                excluded); doctor reports gpu "none" for a stand-in that holds no GPU memory;
                benchmark table in the README
  COST        : Linux only; another user's server shows as "unknown"; 0.2 s sampling can miss
                a shorter peak
  RELATION    : Verifies what `ht ai serve` started
```
