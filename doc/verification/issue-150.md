# Verification for #150

Tests that reopen the runtime owner right after dropping it retry only the lock refusal.

## Targeted checks and mutations (macOS host)

- Commit: `781bfb6be1f52f9e59f15acb13c999c199cd999f`
- Date: 2026-12-14
- umask `022`, non-root UID
- Environment: `PATH` limited to the Rust toolchain, Homebrew and the system directories; the four GitHub token variables are not set.

| Check | Command | Result |
| --- | --- | --- |
| fmt | `cargo fmt --all -- --check` | pass |
| clippy | `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| affected library tests | `cargo test --locked -p rrx --lib -- <13 filters> --test-threads=1` | 105 passed, 1 failed, 1 ignored |
| rrx binary | `cargo build --locked -p rrx --bin rrx` | pass |
| daemon host case, after the build | `cargo test --locked -p rrx --lib -- state::execution::pipeline::tests::b6::host::r5fix::b6_f5_daemon_minimal_environment --exact --test-threads=1` | 1 passed |

The 13 filters select every module whose tests call the helper, the daemon probe test and the restart fixture users:

- `execution::owner::`, `execution::cleanup::`, `execution::pipeline::qualification::`, `execution::results::tests::retained_tests::`
- `runtime::installation::tests::epoch_fence::`, `runtime::installation::tests::b3::`, `runtime::installation::tests::fm_rb::`
- `state::execution::pipeline::tests::b3::`, `state::execution::pipeline::tests::portable::`
- `state::execution::pipeline::tests::b2_stale_step_trigger_after_takeover`
- `state::execution::pipeline::tests::b6::host::r1fix2::b6_f4_goal_abandon_restart_cleanup`
- `state::execution::pipeline::tests::b6::host::r5fix::b6_f5_daemon_minimal_environment`
- `state::execution::pipeline::tests::b9::b9_startup_reconciles_retired_launch_probe`, `state::execution::pipeline::tests::b9::f_k5_takeover_and_recovery`

The one failure in the first run was the daemon host case. It stopped at its precondition, "build the rrx binary before host cases", because the library test run does not build the binary. After the binary was built, the case passed alone. In total, 106 of the 107 selected tests passed and 1 is ignored.

Each mutation was applied alone, and then restored byte for byte. After each one, the worktree was clean.

A mutation counts as caught only if:

- exactly the one target test ran;
- it failed;
- it failed with the expected panic.

| Mutation | Target test | Expected panic | Result |
| --- | --- | --- | --- |
| 150-O1: no retry after `WOULDBLOCK` | `owner_reopen_retries_wouldblock` | `unwrap()` on an `Err` value | caught |
| 150-O4: the entry has no retry window | `owner_reopen_retries_wouldblock` | `unwrap()` on an `Err` value | caught |
| 150-O2: every error is retried | `owner_reopen_returns_other_errors` | "unexpected open attempt" | caught |
| 150-O3: no deadline check | `owner_reopen_returns_lock_error_at_deadline` | "unexpected open after the deadline" | caught |

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
