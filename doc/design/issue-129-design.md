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

## Git process-group cleanup confirmation

Line numbers in this section refer to commit `6fb3ba3c`. The compile-time assertions added afterwards shift later lines of `inspection.rs` and `custody.rs` by three.

`OwnedProcess::stop_and_reap_probe` records a failed group signal or inspection
in `group_error`. On macOS, `EPERM` runs the shared `/bin/ps` inspector while
the leader remains unreaped. The inspector can refuse with a timeout if its
post-spawn observation deadline expires before it collects and validates the
frame. This can surface as `Git group cleanup unconfirmed` during fixture setup.

The inspector in `rrx` uses 250 ms in production and 60 s in macOS unit-test
builds. The 60 s bound matches custody confirmation and gives a loaded host time
to schedule the inspector and drain both streams. A completed frame can settle
immediately. The deadline covers observation through validation. The same
ownership, framing, byte limits, and kill-before-reap checks apply throughout.
`inspect` selects the bound internally via `INSPECTION_BOUND`, derived from
`inspection_bound(cfg!(test))`. Only unit-test entry points can supply a bound.
Git command and qualification deadlines, direct reap bounds, and tracker scans
keep their own budgets.

The unit tests that run the real `/bin/ps` use the 60 s bound. The 250 ms timeout
checks use shims or injected observation failures. The real `/bin/ps` remains
untested at the 250 ms production deadline.

### Rejected alternatives

- Raising the shipped inspector deadline would delay production refusal and
  retain the leader longer during failed cleanup.
- A runtime or environment override would make the observation policy depend on
  deployment inputs.
- Retrying inspection would add new process launches and a new deadline policy.
- Skipping fixtures or accepting incomplete evidence would remove coverage of
  the cleanup contract.

### Impact analysis

| Location | Effect |
| --- | --- |
| `crates/rrx/src/adapter/inspection.rs:21`, `:22`, `:25`, `:665` | Fix the production bound at 250 ms and verify that the effective unit-test bound exceeds it and is at most 60 s. |
| `crates/rrx/src/adapter/inspection.rs:349`, `:363`, `:378`, `:397`, `:405`, `:474`, `:500` | `inspect` supplies the internal bound for collection and validation. The test-only `inspect_with_bound` and `inspect_with_prefix` accept explicit bounds through the same observation path. |
| `crates/rrx/src/adapter.rs:550`, `:573`, `:577` | Native and pipeline custody cleanup use the selected bound through `macos_group_is_dead`. |
| `crates/rrx/src/adapter/git_owner.rs:1496` | Git owner uses the selected bound for the real inspector. Its own deadlines and retained outcomes still apply. |
| `crates/rrx/src/execution/process.rs:291`, `:405`; `crates/rrx/src/execution/pipeline/git.rs:277`, `:637` | Pipeline Git commands and ref updates get the selected `EPERM` inspection window. An unconfirmed group still refuses both operations. This includes checkout for `crates/rrx/src/state/execution/pipeline/tests/b6/host/r1fix2.rs:198` and the exited Git fixture at `crates/rrx/src/execution/pipeline/git/tests.rs:219`. |
| `crates/rrx/src/runtime/pipeline/publication/branch_git.rs:150`; `crates/rrx/src/runtime/pipeline/publication/github.rs:194` | Publication Git and GitHub CLI cleanup use the same window. Both still require successful cleanup and process exit. |
| `crates/rrx/src/execution/process.rs:417`, `:457`, `:632`; `crates/rrx/src/execution/pipeline/qualification.rs:257` | Startup probes get the selected inspection window. They still refuse after their own deadline and join cleanup before relinquishing custody. `b3_probe_cleanup_deadline` injects its own cleanup delay and retains its 500 ms deadline (`process.rs:752`). |
| `crates/rrx/src/execution/process.rs:584`, `:626` | `b5_owned_probe_cleanup` and `b3_probe_default_signal_wiring` keep their negative fixtures live for 120 s and reap them through the existing cleanup path. |
| `crates/rrx/src/adapter/inspection.rs:470`, `:659`, `:924`, `:930`, `:1070`, `:1137`, `:1145` | Shell frame checks and direct selected/global `ps` samples use the unit-test window. Byte caps and live or invalid-frame refusal still apply. |
| `crates/rrx/src/adapter/inspection.rs:1013` | The membership fixture holds its live child's stdin open across successive observations and kills and reaps the child during cleanup. |
| `crates/rrx/src/adapter.rs:546`; `crates/rrx/src/adapter/git_owner.rs:1492`; `crates/rrx/src/adapter/inspection.rs:1302`, `:1310` | Inspector plans for native and Git owner cleanup use the unit-test window for framing and membership checks. `UnknownObservation::Timeout` uses the production budget so it expires before the shim can finish. |
| `crates/rrx/src/adapter.rs:2152`; `crates/rrx/src/adapter/inspection.rs:782`, `:838`, `:902` | Pass 250 ms explicitly for shim inspector expiry, retained output writer expiry, prepared byte-cap refusal and read-error checks. |
| `crates/rrx/src/adapter/inspection/diagnostic_tests.rs:8`, `:276`, `:519`, `:543`, `:564`, `:589` | Diagnostic seams retain their 250 ms inputs, including the injected logical expiry checks. The spawn failure at `:311` takes the shared default but fails before observation. |
| `doc/design/master/agent-adapter.md:453` | Record the current production and unit-test observation limits. |

### Mutation checks

| Mutation | Expected failure |
| --- | --- |
| Return 60 s from `inspection_bound(false)`. | `group_inspection_uses_test_build_bound` detects the production branch selecting the fixture bound. |
| Change `PRODUCTION_INSPECTION_BOUND` from 250 ms. | `group_inspection_uses_test_build_bound` detects the value change. |
| Make the production caller pass 60 s. | The compiler rejects an extra bound argument to `inspect` (callers only). Explicit-bound entry points only exist in unit-test builds. |
| Select the test value in the shipped build: `inspection_bound(true)` for `INSPECTION_BOUND`, or `death_confirmation_bound(true)` for `DEATH_CONFIRMATION_BOUND`. | A `#[cfg(not(test))]` compile-time assertion fails `cargo build` and clippy for non-test targets (250 ms and 2 s). |
| Replace `INSPECTION_BOUND` inside `inspect` with another value. | Not caught by a test; tests run in cfg(test) builds. Known residual risk, limited to that one line next to the assertion. |
| Use the 250 ms bound as the effective unit-test default. | `group_inspection_uses_test_build_bound` requires an effective test bound above 250 ms and at most 60 s. |
| Use the 60 s bound in the real expiry checks. | `native_inspection_timeout_kills_and_reaps_its_trusted_direct_child` sees the shim exit without a frame. `exited_inspector_retained_output_writer_is_unknown_and_watchdog_releases_mutants` hits its 5 s fixture watchdog. The `UnknownObservation::Timeout` case of `real_git_unknown_observations_keep_cleanup_reservation` can accept the complete synthetic frame after the shim sleeps for 2 s. |
