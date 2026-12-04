# Issue 130 test failure investigation

The initial investigation covered eight tests that failed on every run, even alone with one test thread on an idle host. The issue first listed six. The full-suite runs on 2026-12-03 also failed `b8_filter_conditions` and `b8_evidence_quote_length_boundary`, which share the same confirm snapshot fixture. All eight are explained by test fixtures and expectations. Git hooks do not participate in those failures. The follow-up below covers a ninth deterministic failure, `b6_f1_forged_gitdir`.

## Evidence

- `b8_evidence_checks`, `b8_exact_label_set`, `b8_filter_conditions` and `b8_evidence_quote_length_boundary` share a fixture introduced in `92319794`. It passed the temporary directory spelling through to `decode`. When a parent such as `/var` is a symlink, the positive control reaches `file_text` with a noncanonical path and fails before the evidence and label assertions. The fixture now creates the snapshot under the canonical temporary parent. See `crates/rrx/src/execution/pipeline/confirm/tests.rs:9`, `:151`, and `:228`, and `crates/rrx/src/execution/pipeline/confirm.rs:78` and `:224`.
- `b2_fix1_policy_acceptance`, introduced in `f19fbe22`, changes only the profile body and expects rehashing to allow acceptance. `7a4fc6ff` requires equality with the validated plan before checking the digest. `1080d5b1` also binds the validated plan to the request. The test now checks a correctly hashed mismatched profile, a matching plan and profile with a stale digest, and a matching pair with the current digest. See `crates/rrx/src/state/execution/pipeline/tests/fix1.rs:677`, `crates/rrx/src/state/execution/pipeline/bindings.rs:79` and `:102`, and `crates/rrx/src/state/runtime/goals.rs:96`.
- `b2_fix1_rowid_replace`, introduced in `f19fbe22`, matches every registered table. `7a4fc6ff` added `pipeline_task_bindings`, which fell through to `unreachable!()`. The binding case uses the existing second Goal and Task fixture plus a matching profile. A savepoint control proves the insert works with disjoint declared keys and an allocated rowid before the test checks all three explicit rowid aliases. See `crates/rrx/src/state/execution/pipeline/tests/fix1.rs:160` and `:192`, `crates/rrx/src/state/execution/pipeline.rs:26` and `:139`, and `crates/rrx/src/state/execution/pipeline.sql:14`.
- `b2_all_insert_epochs`, introduced in `776c0d4a`, sent bindings through the `owner_epoch` and `body` overrides after `7a4fc6ff` registered the table. The copy helper applies overrides only to existing columns, and bindings have neither `owner_epoch` nor `body` (their epoch column is `accepted_epoch`), so the old probe repeated the same-key replacement and hit `no_replace` instead of the epoch guard. The test now advances the database epoch and retries the original binding, isolating the retired-record guard while preserving the profile match. See `crates/rrx/src/state/execution/pipeline/tests/round2.rs:32` and `:122`, `crates/rrx/src/state/execution/pipeline.sql:14` and `:24`, and `crates/rrx/src/state/execution/pipeline.rs:154`.
- `b9_startup_reconciles_retired_launch_probe`, introduced in `8cfae065`, reopened the state immediately after dropping the fixture's owner handle. The temporary Runtime's IPC accept task still holds an owner reference until Tokio processes the abort. The test now waits up to ten seconds for the old owner to disappear, following the existing takeover tests, then reopens the same database through the normal exclusive lock. See `crates/rrx/src/state/execution/pipeline/tests/b9.rs:1427` and `:2012`, `crates/rrx/src/state/execution/pipeline/tests.rs:621`, `crates/rrx/src/execution/ipc.rs:122` and `:139` (introduced in `07bb9cd1`), and `crates/rrx/src/execution/owner.rs:228`.

## Verification

Host runs on macOS at commit `518a8c63` (clean worktree), 2026-12-04:

| Command | Result |
| --- | --- |
| `cargo test --locked -p rrx --lib -- --exact --test-threads=1 <name>`, once per test, for the eight tests above | 8 of 8 pass |
| Same command for `state::execution::pipeline::tests::b6::host::r1fix::b6_f1_forged_gitdir` after the follow-up fix below (uncommitted worktree on top of `663d5637`, test file only) | 2 of 2 runs pass |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 execution::pipeline::confirm::tests state::execution::pipeline::tests::fix1 state::execution::pipeline::tests::round2 state::execution::pipeline::tests::b9` | 98 pass, 1 fail: `b10_recovery_control_retries_prepare` (`WorkspaceUnverified`) at load average 11-13; it passed 3 of 3 runs alone and in an earlier run of the same command (99 of 99) on identical sources, and #130 does not change it |

The author's first attempt inside its sandbox stopped before running tests (the sandbox denied removal of Cargo's temporary archives); the orchestrator ran the commands above.

## Summary

| Test | Cause | Classification | Fix | Test file changed |
| --- | --- | --- | --- | --- |
| `b8_evidence_checks` | Temporary parent path alias | Environment dependency | Canonical snapshot fixture | `confirm/tests.rs` |
| `b8_exact_label_set` | Temporary parent path alias | Environment dependency | Canonical snapshot fixture | `confirm/tests.rs` |
| `b8_filter_conditions` | Temporary parent path alias | Environment dependency | Canonical snapshot fixture | `confirm/tests.rs` |
| `b8_evidence_quote_length_boundary` | Temporary parent path alias | Environment dependency | Canonical snapshot fixture | `confirm/tests.rs` |
| `b2_fix1_policy_acceptance` | Profile mutation left the plan unchanged | Test defect | Check plan mismatch, stale digest, and matching acceptance | `fix1.rs` |
| `b2_fix1_rowid_replace` | Missing binding case | Test defect | Supply a valid disjoint binding and test the rowid aliases | `fix1.rs` |
| `b2_all_insert_epochs` | Epoch and body overrides named columns bindings do not have | Test defect | Retire the current epoch and retry the original binding | `round2.rs` |
| `b9_startup_reconciles_retired_launch_probe` | IPC task retained the old state lock | Test defect | Wait for the old owner to drop before reopening | `b9.rs` |
| `b6_f1_forged_gitdir` | An earlier registration guard changed the reported error | Test defect | Require the exact `git_control_changed` error | `r1fix.rs` |

No test was stopped for an ambiguous contract.

## Review

One independent review (Opus, round 1) found no High. It confirmed in product code that each of the eight product behaviours is the intended contract and that no change weakens a test. Its two Medium findings concerned this record (the stale verification section and the six-versus-eight count) and are fixed above, with the bindings wording. Deferred Lows: the fixture comment at `crates/rrx/src/state/execution/pipeline/tests.rs:621` still says the owner is drained when `ToolServer::drop` only aborts; the pipeline `work_root` is not checked to be canonical when configuration loads (a symlinked `work_root` stops at the first review with `review_snapshot_changed`); no test changes a CLI pin to another well-formed value without rehashing the policy digest.

## Follow-up on `b6_f1_forged_gitdir`

- **Cause.** On the second `PipelineTestRunner::prepare`, the existing checkout goes through `registered`, which calls `PipelineGit::for_linked_worktree`. That guard resolves the checkout's `.git` marker and requires the target's parent to be the Project's canonical `<common>/worktrees` directory. The forged target is inside the checkout, so the parent check returns `git_control_changed` before the code uses the forged `commondir` or reaches the exact registration check. See `crates/rrx/src/execution/pipeline/tests_runner.rs:90` and `:274` and `crates/rrx/src/execution/pipeline/git.rs:133`.
- **Classification.** Test defect caused by a stale error expectation. The namespace guard refuses the changed gitfile even when the forged directory names the same common repository. The later `test gitfile changed` check still enforces the exact per-checkout registration path for candidates that pass the namespace guard. This fixture cannot reach it.
- **Fix.** The test requires an exact `git_control_changed` error from the second `prepare`. The first `prepare` must succeed. The fixture then redirects `.git` to the forged gitdir with the same common repository, and a successful second `prepare` still fails the test. See `crates/rrx/src/state/execution/pipeline/tests/b6/host/r1fix.rs:29`.
- **Evidence.** `ad004633` introduced the test and the `test gitfile changed` check in `registered`, which compared the marker target with `<common>/worktrees/<checkout name>`. `8e6c9c4b` edited other tests in `r1fix.rs` and left this expectation in place. `f5aaad03` inserted `for_linked_worktree` before the exact-path check and introduced the earlier namespace error. `7253d4c5` added validation of the native routing links while retaining that guard and its ordering.
