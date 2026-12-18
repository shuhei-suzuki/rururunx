# Verification for the batch of #159, #155 and #154

One full local run covers the three fixes merged into `fix/issue-159-batch` on top of `main` with Rust 1.100.1. The targeted tests and mutations of each fix are in its own record (`doc/verification/issue-<number>.md`).

## `scripts/local-ci.sh` at `d70cad642610fee3241c14b0b909505e9a0d2be7` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-18T19:26:03Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1, cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`. Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt 1.11.0-stable, clippy 0.1.100.
- `origin/main`: `9c956537a071e3a6877eea87879c4c6357b4117b` (contained in the commit).
- Just before the start: 1-minute load average 4.7, no rustup override, and none of the compiler, wrapper or target directory variables in the environment.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4776 s) | PASS: 1,851 passed, 0 failed, 35 ignored across all host targets (library 1,556; `git_owner` audit child 44, run one test at a time) |
| host-release (83 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (492 s) | PASS: 1,266 passed, 0 failed, 27 ignored (library 1,039; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The logs of clippy, the tests and the release build contain no compiler or Cargo warning on macOS or Linux. The Linux test log has one warning line, printed by Git in a test (`re-init: ignored --initial-branch=main`).

## Targeted checks on the merged branch

Run on the macOS host at `d70cad64` with Rust 1.100.1, incremental compilation off and `--test-threads=1`, before the full run.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked -p rrx-spawn-hygiene` | 22 passed, 0 failed |
| `rrx` library, filters `cli::endpoint::`, `execution::owner::`, `retained_tests::`, `epoch_fence::`, `state::execution::pipeline::tests::b3::` and `state::execution::pipeline::tests::b4::` | 94 passed, 0 failed, 1 ignored |

The mutations of each fix ran on its own branch before the merge with Rust 1.91.1; their tables are in the three records named above.
