# Issue 156 — git_owner audit child at default parallelism under load

Covers #156 on branch `fix/issue-156`. The outcome is documents only: no product or test code changed.

## Experiment

- Commit: `bcfd86ef` (the design commits merged with `origin/main` `d7a5959b`). Rust 1.100.1 from `rust-toolchain.toml`, macOS 27.2.1, M1 Max (10 CPUs), 2026-12-19 UTC (run folder `20261219T005834Z`).
- The helper (not tracked) exported the commit with `git archive` into a new ignored folder and changed only that copy:
  - E1: the audit child no longer gets `--test-threads=1` on macOS, so it runs at libtest's default parallelism.
  - E2: the audit-only `OwnershipMismatch` diagnostic also shows the ticket's `cancel` and `lost` flags.
  - Both replaced texts were present exactly once in the commit's files.
- The copy's `rrx` lib test binary was built once with `cargo test --locked -p rrx --lib --no-run` and `CARGO_INCREMENTAL=0` (138.5 s). The parent audit test `adapter::git_owner::tests::destructive_private_controls_leave_fresh_production_pool_unchanged` then ran 10 times from that binary with `--exact --test-threads=1`, each in a new session, with a 180 s limit.
- sha256: helper `22db977c…40652`, edited files `b159cd0a…a4f19`, test binary `cbb533f9…7526`, load helper `461be014…2e92`.
- Load: no other full check ran on the machine, so the design's "during another full check" was replaced by a load helper: 14 CPU-bound processes and 4 loops starting a short process (84,878 started), for 262 s around the runs, then stopped. The 1-minute load average was sampled every 5 s during each run. The load rose over the runs (other sessions also used the machine). The helper only starts, stops and reaps its own processes; its stop on a signal, on a failed start and on a signal during start was checked, and three mutations of it failed those checks.
- After the runs the tracked worktree was clean.

## Runs

Child line: tests of the audit child (passed, failed, ignored). Parent line: the parent test.

| Run | Class | Exit | Child | Parent | Load mean (min–max) |
| --- | --- | --- | --- | --- | --- |
| 1 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 48.76 (47.73–49.79) |
| 2 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 50.40 (48.79–52.01) |
| 3 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 50.42 (50.20–50.65) |
| 4 | FAIL | 101 | 41, 3, 1 | 0, 1, 0 | 61.08 (56.75–65.41) |
| 5 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 65.59 (65.41–65.78) |
| 6 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 70.06 (67.64–72.47) |
| 7 | FAIL | 101 | 39, 5, 1 | 0, 1, 0 | 73.69 (72.47–74.92) |
| 8 | FAIL | 101 | 43, 1, 1 | 0, 1, 0 | 78.94 (75.56–82.33) |
| 9 | FAIL | 101 | 41, 3, 1 | 0, 1, 0 | 84.31 (82.33–86.30) |
| 10 | PASS | 0 | 44, 0, 1 | 1, 0, 0 | 89.97 (87.64–92.31) |

10 valid runs, all under load (mean of at least 15): the acceptance condition of 10 valid runs under load is met. 6 PASS, 4 FAIL, 0 INVALID. Each run took 7.5–8.8 s.

## Failures

Lines are of `crates/rrx/src/adapter/git_owner/tests.rs` at `bcfd86ef` (the copy's lines are 3 lower after E1). In every failed run the parent failed at line 163 because the child failed.

| Test | Runs | Where it failed | Operation | Diagnostic |
| --- | --- | --- | --- | --- |
| `actual_release_wake_after_expiry_keeps_waited_diagnostic_without_new_effects` | 4, 7, 8, 9 | line 304, an `exit 0` call returned an error | `exit 0`, whose supervisor the test holds at `after_spawn`; expected to succeed | D |
| `actual_worker_join_precedes_success_and_capacity_release` | 4, 7 | line 479, `printf joined` returned an error | `printf joined`, whose native worker the test holds at `after_reap_send` after the reap; expected to succeed | D |
| `active_ticket_poison_returns_unknown_without_releasing_its_record` | 7, 9 | line 715, expected `SessionLost`, got the error below | `exit 0`, whose supervisor the test holds at `after_spawn` while it poisons the ticket; the shell is expected to exit 0 | D |
| `actual_mixed_capacity_pressure_reports_bounded_jobs_without_new_effects` | 7, 9 | line 1358, expected `ProcessFailure`, got `OwnershipMismatch` | `exit 0` with the `missing_executable` hook, a control expected to fail with `ProcessFailure`; the assertion shows only the kind | none shown |
| `actual_stdout_cap_failure_aborts_and_observes_pending_peer` | 4, 7 | line 623, expected `InvalidInput`, got `ProcessFailure` | `printf` of 65,537 bytes; expected to stop at the output budget | none shown |

D, all 8 diagnostics of the 4 failed runs (2, 3, 1 and 2), word for word:

```
Git ownership preflight failed; waitid (code, exit, signal)=Some((2, None, Some(9))); cancel=false; lost=false; reap=signal: 9 (SIGKILL)
```

The two tests with the `exit 7` controls (`binary_output_and_settled_error_clear_live_uncertainty`, `established_primary_survives_later_inner_frame_loss`) did not fail in any run.

## What the diagnostics show

- What can be said:
  - At observation the shell had already ended by signal 9: `si_code` 2 is `CLD_KILLED`. The reaped status is the same.
  - So, for these 8 diagnostics, `git_owner::observe` did not treat a running child as ended. The observe hypothesis of the design is ruled out for them.
  - `cancel` and `lost` were both false at the diagnostic. So the only cleanup of that operation was the `CleanupAndReap` after the observation, and the operation's own cancel cleanup did not send the signal.
  - The diagnostics come from success-expected shells (`exit 0`, `printf joined`) of operations that a test hook holds after spawn (the supervisor) or after reap (the native worker). They were seen with the audit child at default parallelism under load, in 4 of 10 runs.
- What cannot be said:
  - Which process sent the SIGKILL. Candidates include another test's signal in the same audit child, or something outside the test process. The diagnostic cannot tell them apart.
  - Whether the failures without a diagnostic (two kinds, lines 623 and 1358, 4 failures in all) have the same cause.
  - Whether the failures need default parallelism or load: this experiment had no serial or unloaded control.
- For the 8 diagnostics, the cause is the requirement's first class, "the child's shell actually ended unsuccessfully (by a signal)". The sender is not identified. Finding it is #165.

## Product change

None: no diagnostic shows a defect in `git_owner::observe`, and the cause of the failures without a diagnostic is not determined. The macOS audit child keeps `--test-threads=1`.
