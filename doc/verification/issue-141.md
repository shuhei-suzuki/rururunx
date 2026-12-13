# Issue 141 — local verification

Covers #141 and #146 on branch `fix/issue-141`.

## `scripts/local-ci.sh` at `43050501779d4bb4957a5466cba3d726d6a6556d` (PASS)

This is the run that satisfies the pre-push check. The two earlier runs below failed.

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-13T12:46:08Z. Darwin arm64, rustc 1.91.1, cargo 1.91.1, Docker 29.4.0.
- Linux image: `rust@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad`.
- `origin/main`: `e176d1235e16af6bcad0c62ea238f0edfd553685` (contained in the commit).

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4367 s) | PASS: 1,815 passed, 0 failed, 35 ignored across all host targets (library 1,524; `git_owner` audit child 44; `--test adapter` 19) |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (380 s) | PASS: 1,232 passed, 0 failed, 27 ignored (library 1,009; `--test adapter` 19) |
| source-unchanged | PASS |

## `scripts/local-ci.sh` at `9459ee7d9906958ab647a4ba54f983fb9c498c6a` (FAIL)

- Started 2026-12-12T08:28:38Z. rustc 1.91.1, cargo 1.91.1, Docker 29.4.0.
- Linux image: `rust@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad`.
- `origin/main`: `e176d1235e16af6bcad0c62ea238f0edfd553685` (contained).

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (6402 s) | FAIL: library 1,523 passed, 1 failed, 29 ignored; `git_owner` audit child 43 passed, 1 failed; every other host target passed |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (628 s) | FAIL: library 1,009 passed; `--test adapter` 18 passed, 1 failed; every other target passed |
| linux-container | FAIL (follows linux-test) |
| source-unchanged | PASS |

Two failures:

- **macOS, `git_owner` audit child**: `actual_release_wake_after_expiry_keeps_waited_diagnostic_without_new_effects` failed with "Git ownership preflight failed". The run took 107 minutes for the host tests while other heavy jobs shared the machine. The branch does not change `git_owner`. This is the load-dependent child failure tracked in #139.
- **Linux, `runtime_shutdown_terminates_native_group_and_preserves_uncertain_reservation`**: the blocking one-byte read of the descendant socket returned EINTR, and the test reported that as the socket staying open. This was a defect in the test. Commits `3ca01a2b`, `d216000e` and `43050501` route all three descendant reads through one helper that retries only an interrupted read, within one overall two-second deadline. The remaining precision limit (an EOF observed slightly after the deadline can still pass) is tracked in #149.

## Checks after the test fix at `43050501779d4bb4957a5466cba3d726d6a6556d`

| Check | Result |
| --- | --- |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `--test adapter` | 19 passed |
| The 11 mutations below | same results as at `9459ee7d` (10 caught, 141-A2 survived) |

`d216000e` set the read timeout before the first read. On macOS this failed `stop_reaps_child_and_descendants_and_is_idempotent` with EINVAL, because macOS refuses `SO_RCVTIMEO` once the peer has shut the connection down. `43050501` sets the remaining time only after an interruption and does not treat that EINVAL as a failure. The interruption path itself is not exercised by a test, because EINTR cannot be produced on demand.

## `scripts/local-ci.sh` at `43050501779d4bb4957a5466cba3d726d6a6556d` (FAIL)

- Started 2026-12-13 (local 14:13). Same toolchain and Linux image as above. `origin/main` `e176d1235e16af6bcad0c62ea238f0edfd553685` (contained).
- Every host step passed, including host-test (6455 s, the `git_owner` audit child 44 passed) and host-release.
- linux-test failed: library 1,008 passed, 1 failed, 20 ignored; every other Linux target passed. `runtime::installation::tests::epoch_fence::ef4_terminal_managed_session_is_skipped` could not reopen the runtime owner after shutdown ("another Runtime owns this state root", EAGAIN). The branch does not change this test or the owner lock. Linux runs the tests in parallel, unlike the host. Run alone on macOS, the `epoch_fence` tests passed 5 of 5 (6 tests each). Recorded as #150.

## Targeted tests at `9459ee7d9906958ab647a4ba54f983fb9c498c6a`

Run on the macOS host with `--test-threads=1` before the full run.

| Check | Result |
| --- | --- |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `private_tmp::` | 4 passed |
| `execution::owner::` | 9 passed |
| `codex::transport::` | 9 passed |
| `r1fix` (pipeline host tests) | 15 passed |
| `execution::pipeline::qualification` | 39 passed |
| `--test adapter` | 19 passed |

The first run of `r1fix` and the qualification tests failed with "pipeline startup qualification refused" because the run's environment lacked `USER` and `LOGNAME`, which the qualification environment requires. With both set, every case passed.

## Mutations at `9459ee7d`

Each mutation changes one place in a tracked file. The test named runs, and the file is restored before the next mutation. A mutation counts as caught only when its test fails, not when the build fails.

| ID | Mutation | Test | Result |
| --- | --- | --- | --- |
| 146-P1 | `private_tmp::create` without `.permissions(0700)` | `create_grants_no_group_or_other_access` | caught |
| 146-P2 | `protect` without the mode repair | `protect_repairs_masked_mode_and_rejects_a_link` | caught |
| 146-P3 | `protect` without `verify` | `protect_repairs_masked_mode_and_rejects_a_link` | caught |
| 146-P4 | `discard` leaves removal to `TempDir`'s drop | `discard_removes_an_unlistable_empty_directory` | caught |
| 146-P5 | `verify` follows links (`metadata`) | `verify_requires_a_directory_with_exact_private_mode` | caught |
| 146-P6 | runtime owner creates its IPC directory without the helper | `runtime_ipc_directory_satisfies_publication_contract` | caught |
| 146-P7 | native transport creates its IPC directory without the helper | `native_ipc_directory_is_owner_only` | caught |
| 141-A1 | `ProcessGroup` drop does not kill the group | `runtime_shutdown_terminates_native_group_and_preserves_uncertain_reservation` | caught |
| 141-A2 | natural exit skips `cleanup_group` | `natural_exit_cleans_redirected_background_descendants_before_terminal_persistence` | survived (see below) |
| 141-A3 | terminal state saved before the group is killed | `natural_exit_cleans_redirected_background_descendants_before_terminal_persistence` | caught |
| 141-T3 | test checkout reuse skips the registration comparison | `b6_f1_forged_gitdir_inside_namespace` | caught |

141-A2 survives because, without `cleanup_group`, the leader is reaped first and the `ProcessGroup` drop then kills the group, still before the terminal state is saved. The saved-after-kill contract holds (141-A3 is caught). The reap-before-kill order that remains undetected is tracked in #144.
