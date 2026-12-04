# Issue 129 — Pipeline custody observation windows

## Purpose and decision

Give pipeline custody fixtures time to finish on loaded hosts. Keep the 2 s
production bound and select 60 s at compile time for `cfg(test)` builds of
`rrx`. Leader exit and reap each get their own timeout. The empty-group check
and cookie discovery share a deadline that starts after reap. Expiry fixtures
keep the 2 s boundary and the existing custody, ownership and birth checks apply.

## Rejected alternatives

- Raising the production bound would delay the decision to hold a step.
- An environment override would make custody timing depend on runtime input.
- Ignoring tests would remove custody coverage under load.

## Impact analysis

| Location | Effect |
| --- | --- |
| `crates/rrx/src/execution/pipeline/custody.rs:34`, `:35`, `:38` | Define the 2 s production constant and select the effective 2 s or 60 s bound at compile time. |
| `crates/rrx/src/execution/pipeline/custody.rs:208`, `:227` | Apply the effective bound separately to leader exit and reap. |
| `crates/rrx/src/execution/pipeline/custody.rs:228`, `:230`, `:243` | Start one deadline for both the empty-group loop and cookie discovery. |
| `crates/rrx/src/execution/pipeline/custody.rs:415`, `crates/rrx/src/execution/pipeline/launcher.rs:557`, `crates/rrx/src/execution/pipeline/custody/tests.rs:111` | Apply the same build-specific bound at monitor settlement, launch-record failure cleanup and the leader-birth fixture. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:6`, `:7` | Check the production and test-build bounds. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:150`, `:152` | Allow 60 s for HE07's real scans to succeed. Keep HE05 at 2 s so its 30 s orphan is still alive at refusal. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:294`, `:326`, `:337` | Keep the paused-clock retry-success and match-refusal checks on 2 s. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:346`, `:356` | Keep the limited-scan deadline at 2 s and assert the elapsed time independently. |
| `crates/rrx/src/execution/pipeline/custody/tests.rs:367`, `:368`, `:369` | Keep the deadline at 2 s and supply fixed 2 s and 4 s scan durations to exercise both expiry edges. |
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
| Use `DEATH_CONFIRMATION_BOUND` for the two paused expiry deadlines. | `b4_discovery_retry_deadline` sees 60 s of elapsed time and `b4_discovery_retry_scan_bound` accepts the 2 s scan, failing its refusal assertion. |
