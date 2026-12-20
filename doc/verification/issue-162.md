# Issue 162 — local verification

Covers #162 on branch `chore/issue-162`.

## `scripts/local-ci.sh` at `82b2482e24f10562c9025ab31f904cee226a5aa5` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-18T10:33:06Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1, cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`. Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt 1.11.0-stable, clippy 0.1.100.
- `origin/main`: `18ee2d6e64afb51ad138f20a7e1f2c27c1e3305f` (contained in the commit).
- Just before the start: 1-minute load average 3.9, and no other Cargo process was running.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4508 s) | PASS: 1,839 passed, 0 failed, 35 ignored across all host targets (library 1,546; `git_owner` audit child 44, run one test at a time) |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (469 s) | PASS: 1,256 passed, 0 failed, 27 ignored (library 1,031; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The counts equal those of the last full run with Rust 1.91.1 (`doc/verification/issue-147-batch.md`).

## The compiler that Cargo used on macOS

- Before the run: no rustup override; none of `RUSTUP_TOOLCHAIN`, `RUSTC`, `RUSTC_WRAPPER`, `RUSTC_WORKSPACE_WRAPPER`, their `CARGO_BUILD_*` forms, `CARGO_TARGET_DIR` or `CARGO_BUILD_TARGET_DIR` in the environment; and no compiler, wrapper or target directory setting in the Cargo configuration files that apply. `target/.rustc_info.json` was deleted.
- After the run: the file exists again, was written during the run, and names only rustc 1.100.1.

## Cargo warnings

The logs of clippy, the tests and the release build contain no compiler or Cargo warning on macOS or Linux. `host-clippy` took 1 s because it reused the results of an earlier clippy run of the same sources; that run's log has no warning either. The Linux test log has one warning line, printed by Git in a test (`re-init: ignored --initial-branch=main`).

## Targeted checks

| Check | Commit | Result |
| --- | --- | --- |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo fmt --all -- --check`, incremental compilation off | `54b1ecff` | PASS |
| `cargo +1.91.1 check --locked --workspace --all-targets` (the minimum version line; no code generation or linking) | `54b1ecff` | PASS, no warning or error lines |
| Tests that start the built `rrx`, from an empty target directory: `cli::daemon::tests::` and `b6_f5_daemon_minimal_environment` | `82b2482e` | 5 passed, 0 failed |
| The daemon tests before the lookup was corrected | `7299a35f` | failed: the built `rrx` was not found |

`82b2482e` differs from `54b1ecff` only in documents and `scripts/local-ci.sh`.

The check that the summary names the four tool versions of the container was tried on sample logs: it passes with all four present, and fails when any one is missing or the log does not exist (6 cases).

## Known compiler failure

With incremental compilation on, rustc 1.100.1 stopped once with `Found unstable fingerprints for evaluate_obligation` while compiling `rrx`. The same commit passes with it off. The full run sets `CARGO_INCREMENTAL=0` on macOS, as CI and the Linux container already do.
