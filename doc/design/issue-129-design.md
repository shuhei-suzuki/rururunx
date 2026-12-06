# Issue 129 — Pipeline custody observation windows

## Purpose and decision

Give pipeline custody fixtures time to finish on loaded hosts. The `rrx` crate's
unit-test builds (`cfg(test)`) select a 60 s bound at compile time. Integration
tests run the shipped binary with the 2 s production bound. Leader exit and
reap each get their own timeout. The empty-group check and cookie discovery
share a deadline that starts after reap. Paused-clock unit tests exercise the
2 s boundary of cookie discovery. The existing custody, ownership and birth
checks apply throughout.

## Rejected alternatives

- Raising the production bound would delay the decision to hold a step.
- An environment override would make custody timing depend on runtime input.
- Ignoring tests would remove custody coverage under load.

## Impact analysis

| Location | Effect |
| --- | --- |
| `crates/rrx/src/execution/pipeline/custody.rs:34`, `:35`, `:38` | Define the 2 s production constant and select the effective 2 s or 60 s bound at compile time. |
| `crates/rrx/src/execution/pipeline/custody.rs:212`, `:231` | Apply the effective bound separately to leader exit and reap. |
| `crates/rrx/src/execution/pipeline/custody.rs:232`, `:234`, `:247` | Start one deadline for both the empty-group loop and cookie discovery. |
| `crates/rrx/src/execution/pipeline/custody.rs:419`, `crates/rrx/src/execution/pipeline/launcher.rs:557`, `crates/rrx/src/execution/pipeline/custody/tests.rs:113` | Apply the same build-specific bound at monitor settlement, launch-record failure cleanup and the leader-birth fixture. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:5` | Check both branches of the bound selector and the effective unit-test bound. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:152`, `:154` | Allow 60 s for HE07's real scans to succeed. Keep HE05 at 2 s so its 30 s orphan is still alive at refusal. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:296`, `:328`, `:339` | Keep the paused-clock retry-success and match-refusal checks on 2 s. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:348`, `:358` | Keep the limited-scan deadline at 2 s and assert the elapsed time independently. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:371`, `:372`, `:373` | Keep the deadline at 2 s and supply fixed 2 s and 4 s scan durations to exercise both expiry edges. |
| `crates/rrx/src/state/execution/pipeline/tests/b4.rs:880` | `b4_group_not_empty_holds` leaves a group member unreaped for about 60 s and verifies that expiry refuses proof. |
| `crates/rrx/src/state/execution/pipeline/tests/b6/host.rs:163`, `crates/rrx/src/state/execution/pipeline/tests/b6/host/r1fix2.rs:90` | `he08_platform_escape_held` and `b6_s3_tmpdir_kept_unconfirmed` share a 120 s orphan lifetime with margin beyond the 60 s observation window. Each fixture kills the orphan and waits for its group to disappear after the adoptive parent reaps it. |
| `crates/rrx/src/runtime/pipeline/tick.rs:262` | If the 5 s shutdown join expires while unit-test custody is pending, it returns `ShutdownPending`. The three production stages can also total 6 s and exceed the 5 s join. This issue leaves that production relationship unchanged. |
| `doc/design/issue-106-design.md:629`, `:936`, `:983`, `:1041`, `:1044`, `:1702`, `:1912`, `:1940` and `doc/verification/issue-106-b8.md:16` | Historical uses of `DEATH_BOUND` record decisions and observations from that revision. |

`crates/rrx-process-tracker/src/lib.rs:58` sets a separate 500 ms default per
scan. Exhaustion makes coverage limited, so custody can retry until its shared
deadline. If every scan exhausts its budget, death remains unconfirmed. The
macOS `EPERM` fallback for group cleanup has a separate 250 ms inspector budget
(`crates/rrx/src/adapter/inspection.rs:21`). Both budgets stay as defined.

## Mutation checks

| Mutation | Expected failure |
| --- | --- |
| Select `PRODUCTION_DEATH_BOUND` for test builds. | `death_confirmation_uses_test_build_bound` sees 2 s where it expects 60 s. |
| Change `PRODUCTION_DEATH_BOUND` to 3 s. | `death_confirmation_uses_test_build_bound` sees 3 s where it expects 2 s. |
| Make `death_confirmation_bound(false)` return 60 s. | `death_confirmation_uses_test_build_bound` sees 60 s where it expects the 2 s production bound. |
| Use `DEATH_CONFIRMATION_BOUND` for the two paused expiry deadlines. | `b4_discovery_retry_deadline` sees 60 s of elapsed time and `b4_discovery_retry_scan_bound` accepts the 2 s scan, failing its refusal assertion. |
| Restore the two B6 orphans' lifetime to 30 s. | Timing-dependent flake. Discovery that cannot see the orphan's cookie can keep retrying until it exits and then certify death on a complete empty scan before 60 s. Finding a match earlier can let the fixtures still pass. |
