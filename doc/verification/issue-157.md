# Verification for #157

When the Codex native adapter cannot prepare its IPC directory, the launch failure keeps the fixed message and the whole cause chain.

## Targeted checks and mutations (macOS host)

- Commit: `c01b0934ca1bb143858f6708531ff430dd9fc809`
- Date: 2026-12-16 (JST morning)
- Non-root UID
- Environment: `PATH` limited to the Rust toolchain and the system directories; the four GitHub token variables are not set. The worktree has its own build directory.

| Check | Command | Result |
| --- | --- | --- |
| clippy | `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| Codex transport | `cargo test --locked -p rrx --lib codex::transport -- --test-threads=1` | 10 passed |

Each mutation was applied alone, and then restored byte for byte. After all of them, HEAD was the same commit and the worktree and index were clean. A mutation counts as caught only if `codex::transport::tests::ipc_directory_failure_keeps_the_cause` (run with `--exact`) failed.

| Mutation | Result |
| --- | --- |
| K1: `create_ipc_directory` drops the cause | caught |
| K2: only the outermost context is kept | caught |
| K3: `Create` reports the `Protect` message | caught |
| K4: the preparation always gets the prefix `rrx-` | caught |

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
