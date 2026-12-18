# Issue 155 — local verification

Covers #155 on branch `fix/issue-155`.

## Full local run

Covered by the one full run of #159, #155 and #154, recorded in `doc/verification/issue-159-batch.md`.

## Targeted tests at `998af4d4`

Run on the macOS host with Rust 1.91.1 and `--test-threads=1`.

| Check | Result |
| --- | --- |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | PASS |
| `execution::owner::` and `retained_tests::` (library) | 23 passed, 0 failed, 1 ignored |

## Mutations at `998af4d4`

Each mutation changes one place, the named test runs alone, and the file is restored before the next one. A mutation counts as caught only when the test was built and run, failed, and printed the intended message. The worktree was clean afterwards.

| ID | Mutation | Test | Result |
| --- | --- | --- | --- |
| 155-A | the release check is removed | `owner_reopen_rejects_live_owner_before_open` | caught |
| 155-B | the release check runs after the open | `owner_reopen_rejects_live_owner_before_open` | caught |
| 155-C | the first refusal is returned without a retry | `owner_reopen_retries_wouldblock` | caught |
| 155-D | the routing parent keeps a reference to the old owner | `retained_inspection_ambient_common_directory_cannot_substitute_complete_backup` | caught by the release check, before the child starts |
| control for 155-D | the extra reference is dropped before the check | the same test | passes, as it must |
| 155-E | any errno is retried | `owner_reopen_returns_other_errors` | caught |
| 155-F | the deadline is never reached | `owner_reopen_returns_lock_error_at_deadline` | caught |
| 155-G | the first refusal is returned at the deadline | `owner_reopen_returns_the_latest_refusal_at_deadline` | caught |
