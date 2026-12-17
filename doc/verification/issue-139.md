# Verification for #139

On macOS, the private-pool audit child runs one test body at a time. While the audit runs, an `OwnershipMismatch` from a non-success exit also shows the observed and reaped statuses.

## Targeted checks (macOS host)

- Commit: `445119c37ec15df1ca2c04e3d2e50989b96fdb45`
- Date: 2026-12-14
- umask `022`, non-root UID
- Environment: `PATH` limited to the Rust toolchain, Homebrew and the system directories; the four GitHub token variables are not set.
- Host load: another project's full test run was active on the same Mac during these runs.

| Check | Command | Result |
| --- | --- | --- |
| fmt | `cargo fmt --all -- --check` | pass |
| clippy | `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| git_owner tests | `cargo test --locked -p rrx --lib -- adapter::git_owner:: --test-threads=1` | pass |
| parent audit, 5 runs | `cargo test --locked -p rrx --lib -- adapter::git_owner::tests::destructive_private_controls_leave_fresh_production_pool_unchanged --exact --test-threads=1` | 5 of 5 passed |

In each audit run, the child ran 44 tests, passed all 44 and ignored 1, which matches the inventory of 45. The child's test time was 25.9 s, 26.2 s, 24.0 s, 26.8 s and 33.3 s. The same child also ran inside the git_owner tests above and passed in 22.0 s. The shared deadline is 60 s.

## Mutations (macOS host)

- Commit: `e88f2d4a5d2e5fcf4b661c52c6f1f3047067933e`. Its code is the same as `445119c3`; the commit changes only the design document.

Each mutation was applied alone. Afterwards the file was restored byte for byte, and the worktree was clean.

For every mutation, the parent audit test ran alone. A mutation counts as caught only if all of these hold:

- the parent test ran and failed;
- every expected text appears in the log.

| Mutation | Expected texts | Result |
| --- | --- | --- |
| 139-D1: the diagnostic drops the observed status | the audit child failed; `binary_output_and_settled_error_clear_live_uncertainty ... FAILED`; the message ends with `(code, exit, signal)=None; reap=exit status: 7` | caught |
| 139-D2: the diagnostic drops the reaped status | the audit child failed; the same test failed; the message ends with `, Some(7), None))` | caught |
| 139-P1: private controls use the production pool | the audit child failed; `private controls changed production retained occupancy` | caught |
| 139-K1: the audit skips one more test | `audit inventory changed` | caught |

## `scripts/local-ci.sh` at `423f89f6d76d9465bf54051921f9244e39511f98` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-16T09:20:10Z. Darwin arm64, rustc 1.91.1, cargo 1.91.1, Docker 29.4.0.
- Linux image: `rust@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad`.
- `origin/main`: `25f901d4ad9a3abe7f8ba7042633cdb5aec5f717` (contained in the commit).
- Host load: other projects' jobs shared the Mac during the run. The 1-minute load average was about 24 just before the start, about 17 half an hour in, and about 6 to 10 later.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (6168 s) | PASS: 1,815 passed, 0 failed, 35 ignored across all host targets (library 1,524; `git_owner` audit child 44, run one test at a time; `--test adapter` 19) |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (452 s) | PASS: 1,232 passed, 0 failed, 27 ignored (library 1,009; `git_owner` audit child 41 at the default parallelism; `--test adapter` 19) |
| source-unchanged | PASS |

The same day, a full run of another branch without this change (`478d0b45`) failed in host-test when the `git_owner` audit child ran at the default parallelism under a load average of about 23: 6 of its 44 tests failed with `OwnershipMismatch` ("Git ownership preflight failed"). That run was stopped and is not a record for this issue.

## Not covered here

- No load-free baseline was measured for this change. The 5 audit runs were all under load.
- The audit was not run with the earlier default parallelism and the diagnostic, so the cause of the past failures stays unconfirmed. That comparison is #156.
