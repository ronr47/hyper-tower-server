# Hyper-Tower-Server & Sovereign Tooling Rules

- **Host & Toolchain:** Dellamarie (`x86_64` Linux), Rust (`cargo test`, `cargo clippy --all-targets -- -D warnings`), C11 (`gcc -O3 -march=native -std=c11 -Wall -Wextra`).
- **Standalone Crates:** `ht-agent` and `ht-qbuild` carry `[workspace]` so Cargo does not merge them into the parent workspace; always pass `--manifest-path <crate>/Cargo.toml`.
- **Zero-Warning Gate:** Every Rust edit in `ht-agent`, `ht-qbuild`, or `src/polyglot_header.rs` must pass `cargo test --all-targets` and `cargo clippy --all-targets -- -D warnings`.
- **C Tooling (`~/elf_forge`):** Keep `elf_forge.c` free of unescaped multi-line string literals; build with `-lpthread -lm`.
- **State & Rollback:** Before mutating tracked files, check `git status -s` and rely on `.claude/hooks/pre_edit_shadow.sh` + `.ht-agent/claude_audit.log`.
