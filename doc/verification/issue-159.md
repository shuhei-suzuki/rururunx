# Issue 159 — local verification

Covers #159 on branch `fix/issue-159`.

## Full local run

Covered by the one full run of #159, #155 and #154, recorded in `doc/verification/issue-159-batch.md`.

## Mutations at `875ecfb5`

Run on the macOS host with Rust 1.91.1 and `--test-threads=1`, in an exported copy of the commit. Each mutation changes `crates/rrx/src/cli/endpoint.rs`, all tests of `cli::endpoint` run, and the file is restored. A mutation counts as caught only when the tests were built and run and every test named here failed. Without a mutation, 17 passed and 0 failed.

| Mutation | Tests that must fail | Result |
| --- | --- | --- |
| no inode comparison | `drop_preserves_identical_replacement_descriptor` | caught |
| no content comparison | `withdraw_preserves_in_place_descriptor_changes` | caught |
| only the original length is compared | `withdraw_preserves_in_place_descriptor_changes` | caught |
| neither comparison | `failure_after_publishing_keeps_a_descriptor_that_is_not_its_own` | caught |
| no withdrawal on drop | `failure_after_publishing_removes_the_own_descriptor` | caught |
| the descriptor is reopened by path | `drop_removes_unreadable_own_descriptor`, `failure_after_publishing_removes_unreadable_own_descriptor` | caught |
| a removal error is dropped | `withdraw_reports_descriptor_removal_failure` | caught |
| a lookup error means the file is absent | `withdraw_reports_descriptor_lookup_failure` | caught |
| the report on drop is left out | `drop_reports_withdraw_failure_with_best_effort_stderr` | caught |
| the report on drop can panic | `drop_reports_withdraw_failure_with_best_effort_stderr` | caught |

The first mutation ran on 2026-12-17 and the other nine on 2026-12-18.
