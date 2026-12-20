# Issue 154 — local verification

Covers #154 on branch `fix/issue-154`.

## Full local run

Covered by the one full run of #159, #155 and #154, recorded in `doc/verification/issue-159-batch.md`.

## Targeted tests at `e3dec531`

Run on the macOS host with Rust 1.91.1 and `--test-threads=1`.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy` for `rrx-spawn-hygiene`, warnings denied | PASS |
| `cargo test --locked -p rrx-spawn-hygiene` | 22 passed, 0 failed |

At `0643b502`, before the two review corrections (the pipe in the deadline test, and design wording), clippy for `rrx` passed and `state::execution::pipeline::tests::b4::` gave 30 passed, 0 failed. The `b4` module is compiled only on macOS, so its marker tests do not run in the Linux container.

## Mutations at `e3dec531`

Each mutation changes one place, the named test runs alone, and the file is restored before the next one. A mutation counts as caught only when the test was built and run, failed, and printed the intended assertion. The worktree was clean afterwards.

| ID | Mutation | Test | Result |
| --- | --- | --- | --- |
| 154-D1 | a successful read at or after the deadline is accepted | `successful_reads_observed_at_deadline_are_late` | caught |
| 154-D3 | a late EOF counts as a delayed EOF | `late_eof_is_no_result` | caught |
| 154-D4 | the EOF deadline starts when the read starts | `observation_failures_have_normal_worker_pairs` | caught |
| 154-D4b | the EOF deadline starts in the reader thread | `observation_failures_have_normal_worker_pairs` | caught |
| 154-D5 | a marker seen at the deadline is accepted | `b4_stdin_eof_marker_deadline` | caught |
| 154-D6 | the marker wait sets its own deadline | `b4_stdin_eof_marker_late_start` | caught |

## Not covered

- No test moves the clock while the marker is being checked; the mock clock lands exactly on the deadline.
- On macOS the test pipe gets close-on-exec just after it is created. The prescribed run uses one test thread, so no other test starts a child in that gap.
