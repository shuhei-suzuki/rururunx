# Verification for #149

The descendant read helper in the adapter tests rejects a success observed at or after its deadline.

## Targeted checks and mutations (macOS host)

- Commit: `da68173fd8fda8246f4572c545769533600711c0`
- Date: 2026-12-14
- umask `022`, non-root UID
- Environment: `PATH` limited to the Rust toolchain, Homebrew and the system directories; the four GitHub token variables are not set.

| Check | Command | Result |
| --- | --- | --- |
| fmt | `cargo fmt --all -- --check` | pass |
| clippy | `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| adapter tests | `cargo test --locked -p rrx --test adapter -- --test-threads=1` | pass: 21 passed, 0 failed |

Each mutation was applied alone, and then restored byte for byte. After each one, the worktree was clean.

A mutation counts as caught only if:

- the expected number of target tests ran;
- all of them failed;
- each failure was the `Ok` value reaching `unwrap_err()`.

| Mutation | Target tests | Result |
| --- | --- | --- |
| 149-D1: no deadline check after the read | `descendant_eof_` (2 tests) | caught: 2 failed |
| 149-D2: deadline check moved before the read | `descendant_eof_arriving_after_the_deadline_is_rejected` | caught: 1 failed |

149-D3 removes the recheck after an interrupted read. It was checked by reading the code only, because no test can raise EINTR at a chosen point. Without the recheck, a success after the deadline is still rejected. What changes:

- the helper may wait longer;
- it may return another error kind (for example `WouldBlock`) instead of `TimedOut`.

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
