# Verification for #152

When `ControlEndpoint::bind` fails after publishing the discovery descriptor, the endpoint removes the descriptor and the socket directory if the descriptor is still its own.

## Targeted checks and mutations (macOS host)

- Commit: `4e6367ce`
- Date: 2026-12-15 (JST afternoon)
- Non-root UID
- Environment: `PATH` limited to the Rust toolchain and the system directories; the four GitHub token variables are not set. The worktree has its own build directory, and the `rrx` artifacts were removed before the run.

| Check | Command | Result |
| --- | --- | --- |
| clippy | `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| control endpoint | `cargo test --locked -p rrx --lib cli::endpoint -- --test-threads=1` | 10 passed |
| daemon unit | `cargo build --locked -p rrx --tests`, then `cargo test --locked -p rrx --lib cli::daemon -- --test-threads=1` | 4 passed |
| service | `cargo test --locked -p rrx --lib cli::service -- --test-threads=1` | 2 passed |

The first run of the daemon unit tests failed for a setup reason, not because of the change: they start the compiled `rrx` binary, and `cargo test --lib` does not build it. After `cargo build --locked -p rrx --tests`, they passed at the same commit.

Each mutation was applied alone, and then restored byte for byte. After all of them, the worktree was clean. A mutation counts as caught when the `cli::endpoint::tests::failure_after_publishing` tests failed with it.

| Mutation | Result |
| --- | --- |
| N1: a failure after publishing skips the endpoint's `Drop` | caught |
| N2: `Drop` removes the descriptor without checking that it is its own | caught |
| N3: `Drop` compares only the identity, not the socket | caught |

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
