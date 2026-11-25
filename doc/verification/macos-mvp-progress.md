# macOS practical MVP execution record

## Objective and acceptance

Make rrx supervise real Codex CLI implementation and independent Claude Code CLI
review through tests, fixes, PR creation and CI. Persist explicit Goal criteria,
Task dependencies, execution history and recovery. Demonstrate automatic Task
continuation and two isolated Projects, then a 48-hour window covering at least
five real Issues. These observations do not close full MVP Issue #16, whose
four-Project, review, ownership and other acceptance obligations remain intact.

At the B9 Goal observation and D28 acceptance checkpoint, the design reviewer
confirmed the corrected observation scope at `bb6f2b20`, and the operator's 14
compiled B9/D28 tests passed on the same source. The observation exposes scoped
run/cleanup counts and sanitized global wait metadata. Goal status and existing
queue items share the attention reason. See
`doc/design/issue-114-pipeline-status-design.md` for the exact scope.

The first implementation reviews completed on `ed6bbe6f`. The second and
third rounds returned review bodies on `80eb8bbf` and `83a15b28`. The third
round confirmed the prior launch guard fixes and found two fixture
regressions. The follow-up tests and fixture fixes are on `d78d87f2`. The
host ran the follow-up on `88b38796` with eight passes. The Executor
provider-wait probe case stopped before retry planning at the existing D20
process death confirmation deadline in both the batch and single-case host
runs. The Store-level retry and wait transition passed at `060ccfbf`.
Full local CI is pending.
Automatic tick/release, the next Task and Goal completion path, real CLI
execution through a PR, restart acceptance, concurrency and the 48-hour
dogfood window remain open.

Installed versions observed: `codex-cli 0.171.0`, `2.1.330 (Claude Code)`.
The historical real-CLI wire pins in Plan B are older; this observation does not
qualify the installed versions. Do not silently extend the accepted pin table.

The original implementation checkpoint was `c9a75813`. The source checkpoint
after the design findings is `bb6f2b20599f0b01f15d3853586133171ef375a0`.
The branch remains local while review and verification are in progress.

### Independent review attempt

The fixed review runner was invoked for Opus/design/round 1, model
`claude-opus-5-5`, high effort, maximum 180 seconds, against the clean checkpoint.
The prompt was inside `.rrx/mvp/`; its SHA256 was
`bd25e89e6798ee8311677e28d87e88e089436d9db0eb7f236c509db57d955e3e`
and its size was 1935 bytes. An attempted-send record is retained under
`.rrx/mvp/test-results/`.

Result: exit 3, `precondition: [Errno 1] Operation not permitted: 'ps'`.
The runner created its prompt and empty stdout/stderr files, but no manifest,
state, exit or review body. Inspection of its launch ordering places the failed
supervisor identity check before CLI argv construction and child creation; no
model request or reviewer subprocess was launched. This is not approval. Do not
replace the runner with a path that skips its identity check. Source/security
reviews are also pending; repeating their known failing prerequisite would add
no evidence. Revalidate the environment and normal review restart rules before
launching again.

The retained attempt is in the configured nonagon-review cache under
`rrx-i114-design-r1-20261123`. No background reviewer or product daemon was
started by this attempt.

## Fixed source inventory

- GitHub main and the saved origin/main both resolve to
  `b18cbf016a232b4e58fd503cf1f9c3a3912eeb2e`.
- The primary checkout is older and has a pre-existing deleted
  `rust-toolchain.toml` and untracked `test-results/`. Preserve both.
- Existing unpublished Plan B work ends at
  `fca67bd27cd925c91172e03d9ab9ab77cc985a54` on `feature/issue-106`.
  There are 125 commits on that branch not contained in main.
- Integration branch: `feature/issue-114-codex-mvp`.
- Worktree: `worktree/issue-114-codex-mvp`.
- Integration commit: `72ef74c4a045c87fcb73bb783f93eb37b5b4f1b4`.
  This merge incorporates existing assets; it is not newly implemented or
  independently verified functionality.

| Area | Actual source status | Missing production evidence / work |
| --- | --- | --- |
| Native adapters #5/#6, Driver #95 | Existing custody, native supervision and Driver | `workflow/driven_settled.rs` stops at Commit with SC-N; full workflow unproven |
| CLI subprocess #106 | Unmerged qualification, launch/custody, worktree/adoption, sandboxed tests, review/confirmation/fix APIs | Daemon service explicitly leaves `pipeline_tick` for B9; APIs alone do not execute a Goal |
| Review #9 / verification #12 | Native formal gates and Plan B components have separate contracts | Full native formal acceptance remains open; preserve failures and immutable review revisions |
| GitHub #13 | Existing orchestration contracts | Plan B release integrates a Goal branch; it does not create a GitHub PR |
| Daemon #81 | Merged local service/control API | Closure of the daemon issue does not establish autonomous workflow completion |
| Goal #22/#23/#24 | Persistence, explicit plans, DAG validation and CLI/control foundations | Automatic decomposition, pipeline progression, criteria evaluation and restart acceptance unproven |
| Recovery #14/#96 | Existing refusal/ownership fences and planned recovery | Unknown results must remain held; no blind replay or inferred process death |
| Multi-project #27 | Registry and existing concurrency contracts | Two real isolated Projects, then #16 four-Project evidence still required |

## Execution order

1. Prefer reusing #106 CLI subprocess components for the macOS path. This is a
   working implementation choice, not qualification of that path. Do not complete
   both native and subprocess implementations before obtaining real evidence.
2. Complete B9 status, typed tick/release and deterministic next-Task/Goal checks;
   verify the existing D28 scope-binding increment before relying on it.
3. Complete B10 lifecycle and exact-attempt recovery through the owning daemon.
4. Complete B11 real CLI qualification and single-Task implementation, independent
   review, fix/review and test acceptance. Existing CLI version pins are not
   automatically valid for currently installed versions.
5. Integrate Issue ingestion, PR creation and CI under #13. Reconcile unknown
   external outcomes before repeating a write. Stop before automatic merge.
6. Demonstrate multi-Task Goal continuation and restart, two-Project isolation,
   then the 48-hour/five-Issue dogfood window. Report counts, time, usage,
   interventions, failure/recovery and remaining #16 obligations.

Inkling #116 is deferred. #113/#114/#115 track the Codex Executor / Claude
Reviewer priority separately from their historical Inkling comparison criteria.
Do not check off those historical criteria without evidence or rewrite the
approved safety contracts. Additional adapters, apps and commercial features
are outside this critical path.

## Verification and environment blockers

At integration SHA `72ef74c4`, attempted:

```sh
env -u GITHUB_TOKEN -u GH_TOKEN -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN cargo test --locked --workspace --no-fail-fast --offline
```

Result: NOT RUN (build failed before tests). Cargo/rustc cannot remove their
temporary archive directories: `Operation not permitted (os error 1)`.
A newly created `.rrx/mvp/probe` directory also cannot be removed with `rmdir`.
The same failure persisted through the formal elevated command path. No test
failure is waived; no source assertion failure has been diagnosed by this run.

`git fetch origin` failed with `Could not resolve host: github.com`, including
through the formal elevated path. The GitHub connector can read repository
metadata; its main SHA was compared with the saved origin/main. This comparison
does not replace a fresh fetch for final merge validation.

No new Docker, VM, database or daemon resources have been started. No independent
review or PR has been completed. The 48-hour operation window has not started.

## Resume

1. Read this record and inspect the branch/worktree; retain the primary checkout's
   pre-existing changes. Check GitHub Issue and PR state after interrupted writes.
2. Restore the execution environment's ability to remove its own temporary
   directories and resolve GitHub. Do not change hooks, permission policies,
   authentication or safety contracts to work around refusal.
3. Run local checks on a clean fixed HEAD; keep logs under `.rrx/mvp/` and record
   only sanitized commands, SHAs, counts and outcomes here. Complete the required
   local-ci host/Linux checks before publishing code changes.
4. Obtain independent fixed-revision Claude/Sol reviews with the approved runner;
   preserve packets and results. Fix confirmed findings, then verify the delta.
5. Continue the execution order above. This chat has not installed a background
   process or scheduler; continuation after session exit is not established.

Cleanup is pending for this active worktree, its Cargo outputs and `.rrx/mvp/`.
Preserve necessary records and verify commits/merge before removing it. The
primary clone and historical worktree registrations belong to other work and
must not be pruned as part of this task.

Explicit cleanup of this task's empty `.rrx/mvp/probe`, `targetV46Hqd` and
`targetu25OGd` directories was attempted through the formal elevated path and
also failed with EPERM. Those paths remain. `target/` contains approximately
21 MiB of this task's failed compilation output. The active source worktree must
remain until its changes are verified and incorporated; do not force-remove it.
No Docker resources were created/deleted; reclaimed Docker capacity: 0.

### Host/session distinction confirmed by the operator

In the ordinary host terminal, the operator successfully ran `ps`, removed the
empty `.rrx/mvp/probe` directory and read GitHub's main ref. The returned main
SHA still equals `b18cbf016a232b4e58fd503cf1f9c3a3912eeb2e`.
The probe no longer remains; the other recorded temporary directories still do.
The agent's formal elevated path was checked again afterward: `ps` still returns
EPERM and the same GitHub read still fails DNS resolution. These paired results
locate the observed restriction to this session's command execution environment,
not a general inability of the host terminal to perform the operations. The exact
policy/runtime cause is not diagnosed. No policy, hook or authentication change
was made. Review launch was not repeated; its required process-identity check
remains unavailable. Recreate/refresh the session execution environment before
revalidating checks. Application restart is a diagnostic step, not a proven fix.

### Session recheck at `d846ca8e`

On 2026-11-23 UTC the resumed worktree was clean at
`d846ca8e4dd5483649c9bdbebf7a29c3ec118469`. Only verification documents differ
from the implementation checkpoint `c9a75813`. The host reported Darwin arm64,
Rust/Cargo 1.91.1, Codex CLI 0.171.0 and Claude Code 2.1.330. This version
inventory does not qualify either CLI for Plan B.

| Check | Result |
| --- | --- |
| `git diff --check 72ef74c4 HEAD`; `cargo fmt --all -- --check` | PASS |
| `cargo test --locked --offline -p rrx --lib state::execution::pipeline` with the four GitHub token variables removed | NOT RUN, 0 tests. Exit 101 during dependency compilation. Rust could not remove temporary archive directories (`EPERM`). |
| `python3 -I` with in-memory SQLite, using the four SELECT statements and the fixture schema extracted from `status.rs` | PASS for matching and mismatched profile scopes, scoped run and cleanup counts, wait columns and absence of writes. Removing either scope predicate from each of the three scoped SELECTs changed the expected result in all six controls. This covers SQL only. The Rust integration and call-site mutation checks are pending. |
| `ps -p $$ -o pid= -o comm=` | `EPERM` in both execution modes. Independent design, source and security reviews remain NOT RUN. No reviewer was launched. |
| `git ls-remote --exit-code origin refs/heads/main refs/heads/feature/issue-114-codex-mvp` | GitHub DNS resolution failed in both execution modes. The connector comparison showed main still at `b18cbf016a232b4e58fd503cf1f9c3a3912eeb2e`, which is an ancestor of the checkpoint. Issue #114 is open. Branch and PR searches returned no match for the feature branch. |
| `docker version --format '{{.Server.Version}}'` | Docker socket access was denied. The required macOS/Linux `scripts/local-ci.sh` remains NOT RUN. No container or VM was started. |

The worktree and its ignored `target/` remain active. The test retry left
temporary archive directories under `target/debug/deps/` and an empty build
probe under `target/debug/build/`. An `rmdir` of that probe returned `EPERM`.
No Docker storage was allocated or reclaimed. The next evidence needed is a
clean run of the two Rust tests in `issue-114-test-map.md` and a successful
process-identity check before restarting the fixed-revision review.

### D28 storage checks and B9 wiring at `e4b78ad7`

On 2026-11-23 UTC the worktree was clean at
`e4b78ad754747dfedff0cb2955ef464642058be4`. Ran
`python3 -I .rrx/mvp/test-results/d28-schema-check.py` with SQLite 3.54.0. The
in-memory database loaded the checked-in base, runtime, verification and pipeline
SQL schemas with foreign keys enabled. Two Tasks retained their distinct scopes.
The pipeline insert trigger rejected six invalid bindings covering another
Goal, another Project, a mismatched Project, a stale epoch, a case-mismatched
key and a swapped scope. Table uniqueness rejected Task and key reuse in two
additional cases. Stored bindings matched the original pair after the rejected
inserts. Script SHA256:
`0e2d4c6fecd975bef8dd4537c9094b5d9582264e65b887c6ec73b512d996a55f`.

This is evidence for the checked-in SQL DDL. The Rust `install_schema`-generated
guards, ingress and Store accept transaction, digest readback and executor
effects still need the compiled B9 tests, including
`f_k4_acceptance_atomicity`, `f_k5_binding_guards` and `f_k2a_preflight`.

Source inspection against #106 sections 3.1, 9 and 10 identifies the next
missing B9 wiring:

| Boundary | Evidence and remaining work |
| --- | --- |
| Daemon sweep | `runtime/service.rs` checks qualification and sweeps test cleanup in pipeline mode, then waits. It does not call a pipeline tick. `runtime/pipeline/executor.rs` and `rounds.rs` already expose individual steps that acquire `control_admission` themselves. A tick holding that lock must use operations under the existing guard rather than reacquire it. |
| Task release | `pipeline_release_begin` and `pipeline_release_settle` exist in the Store. The production `pipeline_release_settle` caller in `runtime/pipeline/executor.rs` settles the initial `goal_create` journal while preparing a Task. There is no production caller for `pipeline_release_begin` to begin `task_release` after approval. |
| Continuation and Goal criteria | The Store has `pipeline_claim_run` and `pipeline_complete_goal`. Neither is called from the production daemon. The next Task after release and the final Goal test run still need daemon-level verification. |
| Task readout | At this checkpoint, `GoalStatus` reaches the scoped aggregate projection and `GoalTasks` uses the pre-pipeline projection. The later Task state increment is recorded below. |

The environment recheck still denied `ps`, `rmdir` of the recorded empty Cargo
probe, and connection to the local Docker Unix socket. Direct GitHub access
still failed DNS resolution. No new Cargo build, review, Docker work or external
write was started. Resume the fixed-revision Rust checks and independent review
when their prerequisites work, before relying on D28 for scheduling.

### First compiled tests at `8b0c2f86`

On 2026-11-24 JST the operator ran the status projection unit test in the
ordinary macOS terminal. Cargo compiled `rrx` and its dependencies in 1m38s.
The test passed (1 passed, 0 failed). The clean worktree was subsequently
confirmed at `8b0c2f86ff354369173d3864684e23719efe010d`. The Codex session reused
the resulting Cargo test binary and independently reproduced the unit result.

Each invocation below used `env -u GITHUB_TOKEN -u GH_TOKEN
-u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN`.

| Command | Result |
| --- | --- |
| `cargo test --locked --offline -p rrx --lib status_scopes_rows_and_omits_raw_bodies` | PASS in the host terminal and in Codex (1 test each). |
| `cargo test --locked --offline -p rrx --lib state::execution::pipeline::bindings::tests` | PASS in Codex (5 tests). Covers scope matching, mismatched scope, policy and glob boundaries, and Task content checks. |
| `cargo test --locked --offline -p rrx --lib b9_goal_status_reports_pipeline_hold` | FAIL in Codex (0 passed, 1 failed). The fixture stopped at startup before the Goal status assertions. Its retained state DB records `refused` at `version_probe` for both synthetic CLIs and `qualified` for `platform` and `mode_quiescence`. No assertion about the status behavior was reached. Host execution of this test is pending. |

The sandbox still refused `/bin/ps`. Independent review, full local CI and the
real provider CLI workflow remain pending. The test binary and the failed
fixture's files are retained for verification and cleanup. This was a local
test run with synthetic CLI fixtures. No provider request or Docker resource
was created.

### B9 and D28 verification at `bb6f2b20`

On 2026-11-24 JST the operator ran `cargo test --locked --offline -p rrx --lib
state::execution::pipeline::tests::b9` in the ordinary macOS terminal with the
four GitHub token variables removed. All 14 tests passed in 28.34 seconds.
The run covers the revised Goal status and queue assertions, foreign Project
refusal, Project limit priority, and D28 acceptance, scope binding, adoption,
and recovery cases. Cargo replayed four incremental-directory cleanup warnings
from the managed compilation. The tests ran and passed.

At the same SHA, Opus 5.5/high completed the design re-review. The runner
reported matching model and prompt, clean worktree, and an unchanged before/after
HEAD. The review confirmed that M1–M3 were resolved. Its remaining Medium was
the lack of host execution of the revised integration test, which the 14-test
result above now supplies. Per-Task state display remains on the B9 path. The
latest attempt order has an in-memory SQL negative control. The review body
SHA256 is `5435b81063b384e3aa8c6af681d2ee3a41fd980092760ed2bb7af6dbc6376bb0`.

Managed-session checks at the same SHA used the four-token removal and
`cargo test --locked --offline -p rrx --lib`:

| Filter | Result |
| --- | --- |
| `state::execution::pipeline::status::tests` | PASS, 2. Held-priority mutation failed the intended assertion; a fresh rebuild after restoration passed both tests. |
| `state::execution::pipeline::bindings::tests` | PASS, 5. |
| `cli::transport::tests` | PASS, 4. |
| `runtime::installation::tests::read_surface` | 13 passed, 1 failed. `c_s4d_claimed_driver_is_native_continuation_unavailable` failed at setup (`SETUP: no Driver claim`) before invoking the read API. The same failure reproduced in an isolated invocation. Host result and cause remain open. |

Six in-memory SQL mutation controls, `cargo fmt --all -- --check`, and
`git diff --check 4aa13a87 HEAD` passed. Targeted tests and the design review do
not establish the full local CI gate or either implementation review.

### Implementation review and host diagnosis through `ff9e8cd1`

The normal macOS terminal passed `c_s4d_claimed_driver_is_native_continuation_unavailable`
at `ed6bbe6f8e8fa21895bc189728b7d3582e8a8021` (1 passed, 0 failed).
Sol and Opus completed the first implementation reviews at the same clean
SHA. Their bodies had SHA256
`5566dc10ddf3938811439a19561aff4de174257ecf3cfcc1f31bbc10d3e4d970` and
`0f73b057f5c9e01b0bf8dc16ac7ed003259ac0d4ecac0b904db4325559951359`, respectively.
The later duplicate Sol command stopped before child launch because its output
directory already existed. The recorded first-run body was verified and used.

Commit `1080d5b1` binds the validated plan to the submitted request, checks
scope at launch intent and recovery preflight, preserves committed holds
across launcher calls, and reconstructs Agent inputs before acknowledging a
retry. The follow-up also aligns the Resume reason and indexes scoped status
queries. Test-only commits `a609c149` and `9a074ed7` fixed a nested Store lock
in the launch fixture and corrected the launch-evidence assertions. Commit
`ff9e8cd1` adds test diagnostics for process custody failures.

The following invocations removed the four GitHub token variables.

| SHA | Command or filter | Result |
| --- | --- | --- |
| `cda8abd5` | Host B9 and B8 D28 test modules, default concurrency | Interrupted after 12 passes, 8 reported failures and one stalled test. The fixture acquired its Store lock twice on the same thread. |
| `9a074ed7` | `cargo test --locked --offline -p rrx --lib f_k4_control_pins -- --nocapture --test-threads=1` | Host PASS, 1. |
| `9a074ed7` | `cargo test --locked --offline -p rrx --lib -- state::execution::pipeline::tests::b9 state::execution::pipeline::tests::b8::d28 --nocapture --test-threads=1` | Host 14 passed, 7 failed in 61.58s. The previously stalled test passed. The seven failures happened before their intended adoption, initialization or recovery assertions. |
| `9a074ed7` | `cargo test --locked --offline -p rrx --lib -- state::execution::pipeline::status::tests state::execution::pipeline::bindings::tests cli::transport::tests b2_upgrade b2_rollback c_s4d_attention_queue_derives_typed_items_and_operations f_k4_native_execution_refused` | Managed PASS, 21. |
| `9a074ed7` | `cargo clippy --locked --offline --workspace --all-targets -- -D warnings` | Managed exit 0. Incremental-cache filesystem warnings were reported. |
| `ff9e8cd1` | `cargo test --locked --offline -p rrx --lib b5_executor_flow -- --nocapture --test-threads=1` | Host 0 passed, 1 failed in 4.63s. First scan had `ancestry_unconfirmed=1`; the Store held the step with `death_unconfirmed`. |
| `ff9e8cd1` | Same single case after a 65-second pause and with stdout redirected to a file | Host 0 passed, 1 failed in 7.96s. The incomplete-ancestry deadline and Store hold repeated. The conditional B9/D28 command did not start. |

The macOS process scan had no reported clock, truncation or initial scan-time
limit in either single case. At the fixed source the custody code failed
closed under #106 §3.5.3 and D20. Standalone observations showed that the
same condition can arise from recent launchd children. Their identities were
not retained from the failed cases, so the exact processes remain unknown.
The hold prevents treating the synthetic Agent as exited and leaves D28 host
coverage and the full local CI gate open. The managed session still refuses
`/bin/ps` and its bare Executor fixture fails earlier during startup
qualification. Follow-up review can inspect the fixed source and available
checks while a macOS execution environment suitable for the existing custody
contract is arranged.

### Round 2 review and launch fence follow-up

Sol and Opus returned independent review bodies on clean `80eb8bbf`.
The stopped attempts and their authorized retries used the same prompt
hashes. The verified review body hashes are
`23072a25606a592ee4a5ced8852b18e9e9dbb4578421ae6b45cb5d92ad3a1235` (Sol)
and `1e7b6c5e916dec4ffcd0ebe336a6e00f59054358321a0e64544b948b7a1ad9f8` (Opus).
The runner requested high effort for both. The Sol CLI did not report its
model. The Opus response matched the requested model.

Sol found a remaining bypass of Executor checkout and prompt checks in the
generic launch API and a missing hold on the final Reviewer scope lookup.
`7dd9dd4c` applies the same Executor preflight in the shared launcher and
records the Reviewer failure through the existing held transition. It also
returns the typed Pipeline Resume refusal through the Runtime API and adds
targeted admission and retry checks. `f071409c` exercises the scope check
in the final intent transaction and isolates the late Reviewer failure from
tests that require a process exit. The historical global nonce lookup is a
separate performance improvement. Fix retry continues to derive its input
from the immutable binding and adopted history.

At `f071409c`, 28 selected tests passed, covering launch reason mapping,
custody discovery retry, status, binding, transport, supported schema
upgrades and rollback, native attention, and native mode refusal. The run
used `cargo test --locked --offline -p rrx --lib` with the four GitHub token
variables removed. Formatting, diff checks and the SQL projection controls
passed. Four host integration cases stopped in the managed session at fake
CLI startup qualification before their assertions.

The host ran a clean `417f1e91985ae0e45e22e0cf1885bdd66d717980` on
2026-11-24 JST. All six tests passed in 23.60 seconds with the four GitHub
token variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  f_k2a_generic_launch_refuses_unresolved_scope \
  f_k2f_reviewer_late_scope_holds_before_intent \
  f_k4_acceptance_binds_source_plan b9_goal_status_reports_pipeline_hold \
  b4_prompt_digest b4_before_launch_rechecks_q \
  --nocapture --test-threads=1
```

These are the final scope fence and dirty checkout controls, a Reviewer
scope failure after snapshot preparation, exact admission and acknowledgement
replay, typed Resume refusal, and the existing pre-spawn prompt and CLI
qualification cases. The same source passed 28 selected managed Rust tests
and workspace Clippy. Cargo reported incremental-cache filesystem warnings.
The D20 host gate, Rust mutation runs and full local CI remain open.

### Round 3 review and test fixture follow-up

Sol and Opus returned review bodies on clean `83a15b2810526e25d8e7649e2614ddb3e9d68816`.
The verified body hashes are
`1bedcaa436e2a00cb7c9b86bd79baa312902d2ef39220af10b9e805f4edb0474` (Sol)
and `0148615faba2467a9e6c5de62d629bf20570745df04b7f1834c3da36293eee96` (Opus).
The runner requested high effort for both and verified unchanged HEAD and
worktree. Opus reported saving a plan artifact outside the worktree. The
artifact exists and its modification time falls within the run.

The launch preflight and late Reviewer hold fixes were confirmed in the code.
Sol identified two B4 regressions introduced by the Git checkout fixture.
At `d78d87f2`, the spawn-error test moves and restores the owned checkout
to expose the expected unknown outcome. The provider wait test uses the
previous attempt's real base when constructing its retry. The same commit
adds a one-shot late scope failure, checks the redacted secret hold before
intent, verifies that Resume refusal writes no acknowledgement or Goal
version, and compares the actual synthetic Fix CLI input digest after a
retry with confirmed and rejected findings.

Clean source `d78d87f2505acf9a583abe13a09ad58dd95bc7bc` passed the 28 selected
managed Rust tests and workspace Clippy with the four GitHub token variables
removed. Formatting and diff checks passed. The nine fixture filters for
the next macOS run stopped during the synthetic CLI startup qualification
in the managed session. Several require Agent exit and retain the D20 host
dependency. Scoped follow-up review and full local verification remain open.

### Round 3 fixes on the macOS host

On clean `88b38796906d219163092292606270695ee349ac`, the ordinary macOS
terminal ran the nine filters below on 2026-11-24 JST with the four GitHub
token variables removed. Eight passed and one failed in 106.36 seconds.
The changes between `d78d87f2` and this test revision are confined to this
verification record.

```sh
cargo test --locked --offline -p rrx --lib -- \
  b4_spawn_error_is_unknown f_w4_executor_missing_last_extends_probe \
  f_k2a_generic_launch_refuses_unresolved_scope \
  f_k2f_reviewer_late_scope_holds_before_intent \
  f_k2e_recovery_rebuilds_agent_prompt b9_goal_status_reports_pipeline_hold \
  f_k2a_preflight b5_f1_launch_driver_reason b8_runtime_fix_input_guard \
  --nocapture --test-threads=1
```

`f_w4_executor_missing_last_extends_probe` reached the synthetic Executor's
first exit. The first custody scan reported `ancestry_unconfirmed=1` and
`environment_unavailable=1`. Cookie death confirmation did not obtain a
complete empty scan before the shared deadline. The subsequent
`record_pipeline_limit` refused to adopt the exit with
`pipeline adoption death unconfirmed`. The test stopped before reaching the
fixed retry base or the missing-last-output assertion. The specific process
behind the incomplete scan was not identified. `b4_spawn_error_is_unknown`
and the mixed-finding Fix input recovery check both passed on the host.

At the same revision, the managed session passed 6 `rrx` custody retry and
last-output tests and 29 `rrx-process-tracker` macOS D20 unit tests with the
four GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx -p rrx-process-tracker --lib -- \
  macos::d20 b4_discovery_retry f_w4_last_output_rule \
  f_w4_last_output_file_states --test-threads=1
```

Three managed Store provider-wait tests stopped during synthetic CLI
startup qualification. The single exact Executor probe also stopped there
with the formal elevated command.

### Single host rerun and independent Store regression

On clean `d95fe6ec9809b9059ad896a0b1c1e99f343f3c16`, the ordinary macOS
terminal ran `cargo test --locked --offline -p rrx --lib
f_w4_executor_missing_last_extends_probe -- --nocapture --test-threads=1`
with the four GitHub token variables removed on 2026-11-24 JST. The single
test failed in 6.76 seconds. The first scan reported
`ancestry_unconfirmed=1` and no environment or identity read failures.
The death-confirmation deadline expired and the first exit remained held.
The test stopped at `record_pipeline_limit`, before retry planning. The
conditional Sol rereview command did not execute and no run directory was
created for that revision.

On clean `060ccfbf232a190a07156846871e374b53880d9b`, seven targeted tests
passed in the managed session with the four GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  b2_wait_probe_other_extends b4_discovery_retry f_w4_last_output_rule \
  f_w4_last_output_file_states --test-threads=1
```

The revised Store case uses a fresh database, the real owner quiescence
observation and modeled CLI qualifications and exit evidence. It verifies
rejection of a different retry base, acceptance of the original base, and
extension of the provider deadline and backoff on a probe reported as
`last_output_invalid`. The last-output and discovery retry unit tests cover
classification and the bounded confirmation requirement. The existing B4
end-to-end test still needs a complete native custody scan to observe both
attempts. Sol's scoped follow-up can inspect the fixes while that host check
is pending.

Workspace `cargo clippy --locked --offline --workspace --all-targets --
-D warnings` exited successfully on `060ccfbf` with the same token removal.
Cargo reported incremental-cache filesystem warnings. Formatting and diff
checks passed.

### Round 4 and the Reviewer launch regression

Sol returned a review on clean `b3d99e721273f82a714dc02ebfcef11d6a3161a9`.
The runner recorded unchanged HEAD, a clean exit and verdict `ok`. It pinned
`gpt-6.2-sol` and requested high effort. The CLI did not report its model.
The saved prompt and review body matched their recorded SHA256 values
`64aab7f5ff9ccd287399c5e519fda3d2902b9fa1d6f41699384454aa81753c9d`
and `73c619903c4512cd301e44d48028144f803538ff1d11213baeef1039fe55016d`.

The reviewer confirmed the two B4 fixture fixes and the Fix input regression
coverage. The macOS two-attempt provider-wait test remains blocked by D20 at
the first exit. The confirmed remaining Low concerned the test for Reviewer
scope loss. With the common preflight removed, the final Store transaction
could consume the fault and produce the same hold, satisfying the old test.
The optional checks for rejected input in retry stdin and the outdated
controls reference are follow-up items.

At `2fc495fbbffc7348ed1480622e1d1fafca39a09b`, the regression models
completed Reviewer preparation in a private fixture with the real Store
preflight API. The shared launcher must hold the run while preserving the
prepared tree. The test fails if the launcher reaches the boundary just
before the Store intent transaction. The boundary checkpoint is compiled
only for macOS tests. Existing full-path fixture cases retain the native
qualification checks. The first revision of the new test still needed a Git
child during setup and stopped at managed Git cleanup on `88999ead`.

The one-case mutation temporarily bypassed the shared Reviewer preflight
and verified that the test failed because it reached the Store boundary.
The mutation exited 101 with one failed test. After byte-for-byte source
restoration and a rebuild, the following 32 tests passed with GitHub token
variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  f_k2f_reviewer_late_scope_holds_before_intent b2_wait_probe_other_extends \
  b4_discovery_retry f_w4_last_output_rule f_w4_last_output_file_states \
  b5_f1_preflight_reasons b7_review_budget_reasons \
  state::execution::pipeline::status::tests \
  state::execution::pipeline::bindings::tests cli::transport::tests \
  b2_upgrade b2_rollback c_s4d_attention_queue_derives_typed_items_and_operations \
  f_k4_native_execution_refused --test-threads=1
```

Workspace Clippy (`cargo clippy --locked --offline --workspace --all-targets
-- -D warnings`), formatting and diff checks passed. Cargo reported
incremental-cache filesystem warnings. A final scoped Sol confirmation and
the D20 host test and full local CI are pending.

### Round 5 confirmation

Sol reviewed clean `6b49a32a49e8d87205704a80236c09805de3d9e7` and confirmed
that the Reviewer scope regression fails at the pre-intent checkpoint when
the shared preflight is bypassed. The review reported the Round 4 finding
resolved and no new findings on the scoped test changes. It explicitly
retained the D20 host test as pending. No tests were run by the reviewer.

Runner verdict `ok`, unchanged HEAD and clean exit were verified. The
manifest pinned `gpt-6.2-sol` and requested high effort. The CLI did not
report its model. The verified SHA256 values were
`61b6181b2d976b7d90c3d7f7bf473d97507b40c8337d764e967c685ff93b129c`
for the prompt and
`b9e4cb20b3cd1ceaff45e0d13d79a2add6d074cfaf85a13b5b54b064f220a106`
for the review body. This closes the scoped rereview for the existing
D28/B9 increment. Full local CI and the B4 macOS provider-wait end-to-end
test remain open.

### B9 effective Task states

Clean `537d645ecc6450f7653400edb645a98cb6908722` projects effective states
into both `GoalFacts.states` and the `GoalTasks` page. The existing `TaskState`
values report each Task's latest step, quota or process capacity wait, and
held or terminal run state. The stored Task state remains available in
recorded detail. A Task without a run retains its stored state. The two
authenticated readers validate the scoped Task inventory and read it in the
same transaction as the projection. Slot occupancy reuses the launch
predicate and exposes only the derived state. The richer per-run view,
automatic tick, release and Goal completion remain open.

Ten targeted Rust tests passed with GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  state::execution::pipeline::status::tests b9_goal_status_reports_pipeline_hold \
  b2_wait_probe_other_extends f_k2f_reviewer_late_scope_holds_before_intent \
  cli::goal_facts::tests c_s4a_ c_s4d_attention_queue_derives_typed_items_and_operations \
  f_k4_native_execution_refused --test-threads=1
```

Four in-memory SQLite mutations of the extracted Task read query were
detected. They removed the Goal predicate, removed the Project predicate,
removed the Task join, or reversed latest attempt ordering. These controls
cover the SQL query. Workspace Clippy passed with
`cargo clippy --locked --offline --workspace --all-targets -- -D warnings`
using the same token removal. Formatting and diff checks passed. Cargo
reported incremental compilation cache filesystem warnings.

Independent implementation and security review for this specific read
increment are pending. The B4 D20 real-process scenario and full local CI
remain open.

### B9 Task states round 1 and follow-up fixes

Sol and Opus returned review bodies on clean
`89a8e65ff9cdb09c5d0534f16cd7f4749bf1eaad` with unchanged HEAD and a clean
worktree. The runner requested high effort for both. Sol's requested model
was pinned and unreported by the CLI. Opus reported the requested model.
The verified review body SHA256 values were
`65187492c3e9e596c28dd228f5ebe0708a4ae409b964afba602d71d4549b2c7d`
and `95fc65cdb46c97ae9b7296d534afcad405af1ba69f3f3c85a1a68fa49836ee9e`.
Opus reported saving a plan outside the worktree. Its metadata confirms
the file exists and its modification time falls within the run.

The confirmed issues were the read-time scan of retained steps, acceptance
of a daemon with old Task state semantics, and a missing mismatched Task
binding in the tracked regression fixture. The earlier four controls used
an in-memory SQL fixture. The tracked Rust regression now includes a run
whose Task belongs to another Goal. Other observations about the S4 Task
queue and reporting capacity for planned Test steps are follow-ups.

The slot lookup and the partial index use the same predicate. In SQLite with
1,000 and 10,000 synthetic terminal steps, the empty slot lookup consumed
15,029 and 150,029 VM instructions before indexing and 14 at both sizes
afterward. An unconfirmed held step occupied the slot. Supplying confirmed
death released it. The read projection queries occupancy only when it can
affect a planned process step. Schema 13 validates the exact schema-12
catalog before an atomic migration and refreshes the writer fences. The
control protocol moves to 5 to reject protocol-4 peers before reading the
previous interpretation of `states`.

Removing the Task join from `41829f1c` caused the compiled scoped-state
assertion to fail with an extra `WaitingHuman` Task. The source was restored
byte for byte. On clean `41829f1c5f4362e41328c256ca9082fc35a5417e`, the
following command passed 46 tests with two ignored. All four GitHub token
variables were removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  b2_upgrade b2_rollback b2_slot_occupancy_uses_partial_index \
  state::execution::pipeline::status::tests b9_goal_status_reports_pipeline_hold \
  b2_wait_probe_other_extends f_k2f_reviewer_late_scope_holds_before_intent \
  cli::transport::tests state::read_index_tests state::managed_binding::schema_tests \
  c_s4a_ c_s4d_attention_queue_derives_typed_items_and_operations --test-threads=1
```

Checks include schema-12 wait preservation, rejection of a schema-12
writer after migration, rollback on index creation failure, and rejection
of an older protocol Hello. Workspace Clippy (`cargo clippy --locked
--offline --workspace --all-targets -- -D warnings`), formatting and diff
checks passed. Cargo reported incremental compilation cache warnings.

The earlier 55-case run on `bc4f31f3` had 46 passes, seven endpoint tests
stopped at Unix socket creation with EPERM, and two ignored. An isolated
Unix socket bind also returned EPERM via the managed elevated execution
path. The endpoint tests require the ordinary macOS terminal. Scoped
rereviews, the D20 host test and full local CI remain open.

### B9 Task states round 2, host IPC, and exact v12 catalog repair

On clean `a1a7f47c799f86b6c87c41d9f65d698301c59e01`, the macOS host ran
`cargo test --locked --offline -p rrx --lib -- cli::endpoint::tests
--test-threads=1` with the four GitHub token variables removed. All seven
endpoint tests passed in 4.98 seconds, including refusal of the protocol-4
Hello before a request and replacement of known same-state leftovers. This
run covered the library endpoint tests. The compiled daemon CLI cases
remain pending.

Sol and Opus confirmed the three round-1 corrections and both identified a
new migration blocker on that HEAD. The new v12 in-memory reference had
multiline writer trigger SQL. The original v12 executable saved those
definitions on one line. The protected-catalog comparison uses exact bytes,
so the old database was refused before migration. The v12 test database
used the same new generator and missed the discrepancy.

The runner recorded unchanged HEAD and a clean exit for both reviews. The
verified body SHA256 values were
`7631ddf0a430cf3aaa1f521dc31577682bd9b0915d55bd49a4d05203d8023d48`
and `b384475385d2a2d01629d9ece3087c272fe6ecb00bafbe4a813c5e314184f27d`.
It pinned both requested models at high effort. The Sol CLI did not report
its model. The Opus CLI reported a match.

At `271c58df908069f6e5c14cf74af493c6d7538689`, the legacy reference uses the
original v12 trigger definitions. An independent SQLite comparison extracted
the templates and table names from `89a8e65f`, installed the triggers in
memory and compared the sorted `sqlite_schema` name/SQL pairs with the fixed
reference byte for byte. All 32 pairs matched. The test fixture checks their
compact JSON SHA256 against the pinned old-source value
`f46e4a95aa01485145dc83b227f8ad6d8f4d1b8e25414eedffa0e7811a49c51c`.
The comparison also matched the current v13 definitions against `a1a7f47c`.
The rollback case now requires `SQLITE_AUTH` from the intentional DDL
denial before checking that the original catalog and version survived.

The same 46-test set from the previous section passed at `271c58df` with
two ignored. A build temporarily routing v12 through the multiline writer
generator ran the exact filter
`state::execution::pipeline::tests::b2_upgrade_v12_preserves_wait_and_fences_old_writer`.
The frozen comparison failed, with digest
`50795101bdd96e6b6b4ca0437071f32f5d354577b81b3f524bddd308e42083d6`
instead of the pinned digest above. After restoring the source, the
following four tests passed with the four GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  b2_upgrade_v12 b2_rollback_v12 b2_slot_occupancy_uses_partial_index \
  --test-threads=1
```

Workspace Clippy (`cargo clippy --locked --offline --workspace --all-targets
-- -D warnings`), formatting and diff checks passed. Incremental compilation
cache filesystem warnings were reported. For the earlier Task join mutation,
the exact Rust test was
`state::execution::pipeline::status::tests::task_states_scope_latest_attempt_and_waits`.
The mutated result contained `WaitingQuota` and an extra `WaitingHuman` Task.
The expected result contained only `WaitingQuota`. The mutation was restored.
Scoped migration confirmation, compiled daemon CLI tests, real-process D20
acceptance, and full local CI remain pending.

### B9 Task states round 3 and compiled daemon CLI

On clean `1be7fbcb3039e38b844b9b7413bd72abe5c8f3b0`, the macOS host ran
the compiled daemon integration tests with four GitHub token variables
removed. Both cases passed in 3.11 seconds:

```sh
cargo test --locked --offline -p rrx --test daemon -- \
  c_s1e2_daemon_start_replaces_known_leftovers_only \
  c_s4i_compiled_readers_never_fall_back_to_the_store --test-threads=1
```

Opus reviewed the same fixed revision at high effort and confirmed the v12
migration repair without required findings. It independently reproduced both
the old trigger fingerprint and the multiline mutation fingerprint using
SQLite. It also checked exact catalog validation, wait retention, the writer
contract fence, and rollback after DDL denial. The runner recorded unchanged
HEAD, a clean worktree, verdict `ok`, and a matching `claude-opus-5-5` model.
The verified prompt and body SHA256 values were
`acce7c832774961c85a82fda776af8befba8764f56cf1b3f7755f25903539cb2`
and `ab94eeee571a3e875dda6b284ce2649d50dc6b721d528896511b07f161aa50d4`.

An optional full-v12 catalog fingerprint can extend the targeted legacy
writer fixture. Earlier development-only v12 layouts predating the cleanup
writer guards remain subject to exact catalog validation. The Task state
increment and its scoped review are complete. The real-process D20 case and
full local CI remain open, as do automatic tick, release, and Goal completion.

### Targeted diagnostics for the remaining D20 host case

A read-only standalone tracker probe took three fresh scans with its own
synthetic cookie. All three were complete with zero matches and zero
unconfirmed ancestry. These observations describe the current host process
window. They do not certify the Executor's real-process launch and exit.

At `0d6074841c40a83cc3e853137fa8818404726712`, the opt-in
`RRX_TEST_D20_ANCESTRY=1` diagnostic reports the first unconfirmed ancestry
sample for each test custody confirmation. It counts candidate births
before and at or after the recorded leader birth, or the launch wall mark
if the leader birth is unavailable. The sample reports how many candidates
fit in the tracker diagnostic list. It contains counts and a mark type.
The birth comparison is diagnostic context. The production death predicate
and bounded retry continue to require a complete scan with zero matches.

On clean `0d607484`, the following command passed eight `rrx` cases and 29
`rrx-process-tracker` cases with all four GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx -p rrx-process-tracker --lib -- \
  macos::d20 b4_discovery_retry b4_death_requires_every_observation \
  f_w4_last_output_rule f_w4_last_output_file_states b2_wait_probe_other_extends \
  --test-threads=1
```

The executable short-lived platform case `he07_short_lived_platform`
passed in 0.64 seconds with ten discovery attempts. Workspace Clippy,
formatting and diff checks passed. The managed build ran the single
`f_w4_executor_missing_last_extends_probe` test with the diagnostic enabled.
The synthetic CLI was refused during startup qualification before launch,
so no ancestry sample was available in that run.

### Native macOS D20 and provider wait regression

On clean `9c4abcd1062b52f68a42f51d2a052a38e9087760`, the ordinary macOS
terminal ran the real-process Executor regression with four GitHub token
variables removed:

```sh
RRX_TEST_D20_ANCESTRY=1 cargo test --locked --offline -p rrx --lib \
  f_w4_executor_missing_last_extends_probe -- --nocapture --test-threads=1
```

The case passed in 10.08 seconds. It covered custody confirmation and
the provider wait extension for a missing last-output file. The run
emitted no unconfirmed-ancestry diagnostic sample. Cargo reported
permission warnings for incremental-build directories and completed
the test successfully. The log is
`.rrx/mvp/test-results/host-9c4abcd1-d20-ancestry.log`.
Earlier unconfirmed ancestry observations remain recorded. Broader B9
host acceptance and full local CI remain pending.

### Goal check continuation and first implementation review

At clean `d4977fe7b4bc9bf203f0fbf71ad3a0a8395c5b9c`, an intermediate
passing Goal check adopted its result, recorded the cleanup obligation
and planned the next pinned command in one Store transaction. Thirteen
targeted tests and workspace Clippy passed in the managed environment.

On the ordinary macOS host, the seven-case invocation passed six cases
in 22.27 seconds, including atomic adoption, completion and failure of
a single-command Goal, and launch of the next Goal check during cleanup.
It removed the four GitHub token variables and ran:

```sh
cargo test --locked --offline -p rrx --lib -- \
  goal_check_successor_is_atomic b6_s1_goal_middle_failure_retried \
  b6_f6_cleanup_boundary b6_goal_runtime_complete b6_goal_runtime_failed \
  f_k2a_preflight f_k4_acceptance_binds_source_plan \
  --nocapture --test-threads=1
```

`b6_s1_goal_middle_failure_retried` failed at adoption after incomplete
ancestry discovery and a custody death-confirmation deadline. Its
end-to-end recovery assertion was not reached in that run. The isolated mutation
omitting the successor insert failed at the expected atomicity assertion.

Both high-effort read-only reviews completed at the fixed SHA with a
clean worktree. Sol requested two changes to close direct test adoption
and enforce profile order at entry and during continuation. Opus passed
its contract review and identified both concerns as improvements. The
Store code confirmed both concerns. The follow-up prohibits direct
Goal-test adoption, validates ordered passing history with a recoverable
hold, and allows a legacy adopted result to plan only its exact successor.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `bcde59f6b857a6325e476cd3bc6bdf8f9a2cbac5f5c79e1265c7a6c87d70cbd8` | `0e69ee3698d51fc54ebdea4c99345620fe73628a4e901e116c54ab5003bfa575` |
| Opus | `1c9bc20e0f20e89e3c415ed7133c9352e692279b2c50c2fd2a4a5f0f47649e61` | `45376a0feeb3b974dffa81e86e1af2208e36a09ef1813311e144c7673edea20c` |

### Ordered Goal check rereview and native recovery

On clean `f18c36248ba0e33c08fdc5b9fee17f6d0fa5109f`, the macOS host
removed the four GitHub token variables and ran:

```sh
RRX_TEST_D20_ANCESTRY=1 cargo test --locked --offline -p rrx --lib \
  b6_s1_goal_middle_failure_retried -- --nocapture --test-threads=1
```

The case passed in 8.01 seconds. It held the failed middle command,
retried the same command, continued in profile order, and completed the
Goal. Two incomplete discovery observations were followed by successful
custody confirmation. Fourteen focused managed tests on the same SHA,
including `goal_check_successor_is_atomic` and
`goal_check_requires_ordered_passes`, passed along with workspace
Clippy, formatting and diff checks. The variant at `f149a537` which
bypassed prefix validation reached the expected failure at the held-state
assertion. Removing the retry check at `f18c3624` reached the expected
failure at the preflight refusal assertion.

The high-effort Opus rereview confirmed both required fixes without
further required findings. The runner recorded matching model, fixed
HEAD and a clean worktree. The verified prompt and body SHA256 values
were `16d036a447ae5a650c2b803a3a935963f56646315bada10fa357434b0a7dbf5b`
and `dd66f4cfd18a59743debdbc57e844fe9fb09c4cf8cdce035bdc5e25fd9e91cef`.

An old split-adoption run can use the Store's guarded successor planner.
There is no daemon caller for that case yet, and no production writer
created such a run on the unreleased branch. An invalid index on a
generic retry remains held by the Store check. These notes do not
block the scoped Goal check increment. The automatic daemon tick,
task release and settlement, and full local CI remain open.

### Task release intent and first implementation review

On clean `fed2cecae7809ced3c7eb1392e0d1959242584ea`, 16 focused Store,
custody, and status tests passed with the four GitHub token variables
removed. Workspace Clippy, formatting, and diff checks passed. The
ordinary macOS terminal reproduced the expected regression failure
after removing the Store's approval check from an isolated copy.
The verification copy and its build artifacts were removed.

The fixed-SHA Sol and Opus reviews confirmed that the Store requires a
fresh decision and writes the approval reference and pending journal
atomically. The reviews found two older process-slot fixtures still
using the generic launch path, a missing hold when the planned
release's profile or scope no longer verifies, and gaps in the
approval-field reservation and negative tests. The follow-up uses the
existing round hold handling, reserves the approval reference for
Store writes, moves the fixtures to journal-backed setup, and checks
both disallowed decisions and invalidated inputs.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `4308ff827c746ba2407ba6bb9245e717e296c3016268c3d7d4ea60617a90b8d8` | `70e9b929a0a93c5b143b4a65501c4536c20818950ca2bf1ac979e00aff6803dc` |
| Opus | `5a15370bd90965c99958bdb472d7e02e16221c3507443964358219b1950cc1e0` | `764dcedeb7bf2d9b8d325aa7deedd1b66feed00469a368ac71294b4cf9138ac4` |

### Release intent rereview and macOS process-slot observation

At fixed `07d7805343df1a3c07cc1c90b9469512e3471d28`, 19 focused
managed tests passed. Workspace Clippy, formatting, and diff checks passed.
The macOS host ran `b4_release_not_counted` with the D20 diagnostic and
the four GitHub token variables removed. The launch returned Started.
The test then failed at the provider outcome assertion after
death confirmation timed out. The diagnostic counted one unconfirmed
ancestry candidate born before the recorded leader. This is evidence of
a successful launch beside a release journal and a failed end-to-end
test. The test now checks real child entry while the release is running.
The separate custody tests still require complete death evidence.

The host mutation removing the release decision comparison made the
negative test fail at its expected refusal assertion. Both high-effort
reviews finished at the same clean SHA and confirmed the first-round
fixes. Sol found that a still-invalid TestsProfile could consume a
release retry attempt, and that the approval assertion could not
distinguish the base from the adopted head. The follow-up revalidates
the profile before accepting a retry, exercises recovery after fixing
either input, and checks the approval reference at a distinct head.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `9681feef81e3b81ee22ac0bffef1c7b4568cb16ff99fcacbcaedb2a0f59b48da` | `3f3db2e936483ff54b87e5ff35e05341c97fef9e9728d597daf7de7aec2c94e1` |
| Opus | `efefe24c5a8262c87af89bd50ed165c9900ae9105a4820bbe675dccf0ecdf462` | `a117da9c2478ff83ecd77f4a1b41a57062115d1a501d44e796e25060f3f18d47` |

### Release retry and process-slot acceptance

On clean `37c4067181fe91bd8f691a44385f72b336e5a87b`, the macOS host
removed the four GitHub token variables and ran:

```sh
RRX_TEST_D20_ANCESTRY=1 cargo test --locked --offline -p rrx --lib \
  b4_release_not_counted -- --nocapture --test-threads=1
```

The case passed in 5.21 seconds. It verified real child entry while the
other Project's release remained running. The isolated host mutation
removing the release retry check made `release_intent_holds_changed_context`
fail at the expected assertion. The temporary archive and build files
were removed. The unmodified revision passed 19 focused managed tests,
workspace Clippy with `-D warnings`, formatting, and diff checks.

Sol's high-effort third-round review confirmed both remaining fixes
without new findings. The runner recorded a successful exit, the fixed
HEAD before and after, and a clean worktree. The verified prompt and
review SHA256 values were
`f5a23d96af2066536b780cc966a5323c8655cfc476d69fbdc29a3423be98d55f`
and `9aef2116096f7d9cc6074b25e4c42752b4117f23554a648bec3a2edda65f64b1`.

The release intent and retry increment is verified. Git ref updates
and their settlement under the runtime boundary, the automatic daemon
tick, and full local CI remain open.

### Runtime release on the macOS host

On clean `78d44a67d3cf90ea41a6e39b6dd5fc04ef73e54c`, the host ran
`b9_release_ref_observation` and `b8_runtime_fix_flow` with
`cargo test --locked --offline -p rrx --lib`, removing the four
GitHub token variables. Both passed in 24.26 seconds. The isolated
mutation bypassing the final release approval check failed at the
expected assertion in `release_intent_records_pinned_round`. The
unmodified revision also passed 20 focused managed tests, workspace
Clippy with `-D warnings`, formatting and diff checks.

Sol and Opus completed the first independent review on the same clean
HEAD. Each runner returned 0 and recorded an unchanged HEAD and clean
worktree. The prompt hashes match the prepared packet ledger.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `cae01a4d981f7e44041a7c997e83d611ccf67cdbac8eda5f44f926934d8b8e12` | `e9a503a975df1d4d3f868f02a61f3663c6e349d3108c8f19abda37866f959425` |
| Opus | `9487f232537933c99828c3ddf70939c21121fe8089df16fe3b6a2438214f3ee2` | `627aaa44c21d5fd96482fb118edb8e013a31df629d31dade493932b88137b019` |

The review found gaps in the cross-owner lifetime of the Git writer,
registered repository identity, and recovery after a held release.
The two passing host cases establish the normal release path on this
revision. Runtime release acceptance remains open while these findings
are addressed.

### Runtime release, second implementation review

The ordinary macOS terminal ran nine cases on clean
`039686329cec90f5105e16e6756e164d3eb9b0d9`. Eight passed in a 15.27-second
run, covering Git ref transactions, worktree use, prepare, cancellation
settlement and release retry. `b8_runtime_fix_flow` stopped at Executor
adoption before Task release, after process custody could not confirm
death within the deadline. The first scan reported one unconfirmed
ancestry candidate with a birth before the leader mark. This run provides
no end-to-end Task release result. The managed checks on the same SHA
passed all six selected Store and status tests, workspace Clippy, formatting
and diff checks.

Sol and Opus completed the high-effort second review on that same clean HEAD.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `fbc764a3f6c952d221f9304f418a2c5ce93aaa164bc685d3713979f86af33a19` | `485b7ebd14ca3b2b9989e6d3d90c5c745b04670d84c0f7f2a5aa9d2d255d3b43` |
| Opus | `30bd1164997c66abeee846785fb6ba4ba84301cfe85fd8a58aa2a5e409b83161` | `82fb7db3b1337180376850ece5adbffa8f56076566eb89f2065465e3b1cacdda` |

The scoped follow-up binds Git children to the registered canonical
metadata directory, reads and hashes observed commit objects, reconciles
Goal creation receipts independently of Task worktree presence, and lets
Git close its prepared transaction after a lost exchange before forced
cleanup. Git probes in isolated synthetic repositories confirmed that
explicit routing survived a changed checkout pointer, that a linked
worktree used the registered metadata, and that ref lookup could succeed
with an unreadable commit. The empty probe directories
`i114-git-binding-sjujzs87` and `i114-commit-read-rg9oz7fd` under
`.rrx/mvp/` could not be removed in the managed session.

### Runtime release, third implementation review

On clean `ca5067df53a36b4408112753f2adb9d5a9b44f3d`, the ordinary macOS
terminal passed `b8_runtime_fix_flow` in 25.48 seconds and all ten selected
Goal ref and prepare tests in 29.96 seconds. The tests included the
prepared-lock timeout, changed Project Git pointer, unreadable commit and
already-applied Goal creation. The isolated mutation removing the
commit-content check failed at the expected assertion in
`b9_release_unreadable_commit`. Its archive and build directory were
removed. The host logs under `.rrx/mvp/test-results/` are
`host-ca5067df-release-e2e.TlMEC4`, `host-ca5067df-goal-ref.H1HfKO` and
`host-ca5067df-mutation.wF47Sv`. On the same SHA, 11 focused rrx tests
and 29 D20 tracker tests passed in the managed session, together with
workspace Clippy, formatting and diff checks.

Both reviewers completed on the same clean HEAD.

| Review | Prompt SHA256 | Review body SHA256 |
| --- | --- | --- |
| Sol | `b5935564a4fc089f54ffd6fea7ae5faba882d8098c7dd6ca6f985ff435761425` | `26712ea4898d4a45925dafb4770c5953837cabdae508a6450d486c369581ac1f` |
| Opus | `95b5b80f487a6dcb854f75931bf5402f6ced9a580cdaf2d3cfee66f39b6c25e1` | `7a1d639ebff953a76882ff379fbc9dc9ddae66951811631cfca18e09027e3f6e` |

Opus confirmed the timeout and Goal creation authority changes. Sol
found a Task-side Git routing gap before the initial checkout and a
case where a missing Task parent still prevented settling applied Goal
creation. The follow-up checks the linked worktree registration and
uses it for writing the Task and test checkouts. It settles applied Goal
creation before inspecting Task materialization paths. The recovery
procedure now describes the journal inventory for both recovery
actions and the requirements for settling a Goal creation.

### Linked checkout verification and scoped Sol follow-up

The ordinary macOS terminal passed all five selected checkout and recovery
cases on clean `f5aaad039c19187c5650568c4c3380e9c4f8a4f0` in 26.79 seconds.
The isolated reverse-link mutation failed at the expected
`for_linked_worktree(...).is_err()` assertion, and the copy was removed.
The script used `rg`, which was unavailable in the operator's shell. The
saved log establishes the expected failure, and the script now uses the
system `grep`. The separate end-to-end test stopped when a test launch
did not return `Started`. The log did not report its launch state or
reason. The fixture now shares the existing single admission-wait retry
and reports the step state and reason on failure.

Sol completed the scoped follow-up on that same SHA. Prompt SHA256 was
`354baceb7558c4bbbe437da318fd0bf43ab5be16c9659ed28bb0acf1a83e8179`.
Review body SHA256 was
`dccdda6e89dd73f38230339282c283e78029509c5d815ad73b0e066be10ab9c8`.
It confirmed the previous two fixes and found one missing on-disk link
check. The next change validates all three Git routing files during
binding and revalidation, so Git children and the ordinary Git that an
agent may invoke agree on the Project common directory.

### Linked worktree routing and final scoped review

On clean `7253d4c55bd8f643a0da54c595577bdd20f489df`, the ordinary macOS
terminal passed `b9_linked_worktree_rejects_foreign_commondir`,
`b9_release_linked_worktree_binding` and `b5_prepare_reconciles_applied_creation`.
The four-case checkout run finished in 14.28 seconds with one failure.
`b6_checkout_rebuild` stopped at the D20 process death confirmation deadline.
The separate `b8_runtime_fix_flow` run failed after 21.42 seconds at Executor
adoption following the same confirmation timeout, before release. Both runs
used `cargo test --locked --offline -p rrx --lib` with `--nocapture`,
`--test-threads=1`, `RRX_TEST_D20_ANCESTRY=1` and the four GitHub token
variables removed. Logs under `.rrx/mvp/test-results/` are
`host-7253d4c5-checkout.ngdYHG` and `host-7253d4c5-release-e2e.s0XyH0`.

The ordinary macOS terminal retried only `b6_checkout_rebuild` and
`b8_runtime_fix_flow` on clean `c651be60`, whose only difference from
`7253d4c5` is this verification document. The retry used the same Cargo
options, diagnostic and token exclusions. Both tests passed in 30.49 seconds
and the command exited 0. The log is `host-7253d4c5-d20-retry.nMEUKY`.
D20 reported incomplete discovery during both tests and confirmed process
death within the existing deadline on this run. The initial timeouts are
retained as evidence of intermittent native confirmation failures.

The host script skipped its Cargo archive mutation after the checkout failure.
A separate `rustc --test` harness used the binding code, regular-file reader
and regression test from the same SHA with the locked dependency artifacts.
The original passed. Removing only the `commondir` check reproduced the
expected assertion failure in `b9_linked_worktree_rejects_foreign_commondir`.
The log is `7253d4c5-link-guard-standalone-negative.log` in the same directory.
On this SHA, 12 focused rrx tests and 29 D20 tracker tests passed in the
managed session, along with workspace Clippy, formatting and diff checks.

Sol's fifth review of the `f5aaad03` to `7253d4c5` diff completed on the
unchanged clean HEAD with no required fixes for the routing check or the
Goal creation recovery contract. The read-only reviewer ran `git diff --check`.
Prompt SHA256 was
`3efcbf8d94e410333e02eccd2c79f54e5b431c14ba131b69ea70d7815398fc1d`.
Review body SHA256 was
`39eb666caa7c5183a3f0ae397463ff4a6ebdce09dd4f6b870418bc59e65037de`.

The targeted runtime release and recovery verification and its independent
review are complete. The daemon's automatic `pipeline_tick`, B10 operator
recovery and full local CI remain open.

### Daemon tick baseline

The CLI pipeline service loop currently checks startup qualification and
sweeps test cleanup. The individual launch, adoption and release entry
points acquire `control_admission` themselves. The scheduler must share
that boundary with action selection and dispatch, so it cannot hold the
lock and call an entry point that tries to reacquire it. The service must
also retain the `StepCustody` returned by a launch. Dropping that handle
closes the stop channel. The selection, dispatch and custody paths need
integration coverage before the sweep is enabled.

On clean `c10b8b8b`, the managed session established a baseline with the
following locked, offline tests and the four GitHub token variables removed:

```sh
cargo test --locked --offline -p rrx --lib -- \
  b2_fix1_cancel_before_prepare b2_fix1_goal_base_release \
  goal_check_successor_is_atomic f_k2d_store_retry \
  b2_pipeline_refuses_native_goal --test-threads=1
```

`goal_check_successor_is_atomic` passed. The other four fixtures were refused
by startup qualification before reaching their assertions. This run took
1.38 seconds and exited 101. The native release and checkout results above
are separate runs.

### Shared admission for daemon dispatch

`0653d389` moves Fix context and input validation into `control_admission`.
These reads can commit a hold, so the control boundary starts before the
first read. Each launch role can now pass the same acquired guard through
preflight and launch. `cc1ab3af` supplies corresponding guarded entry points
for prepare, Executor initialization, result adoption, round advancement and
release. The daemon sweep still needs the action selector, dispatcher and
retained custody.

On clean `b04e7420`, with the four GitHub token variables removed, this run
passed six tests, including the new contention regression and its positive
control after the guard is released:

```sh
cargo test --locked --offline -p rrx --lib -- \
  b9_fix_preflight_waits_for_admission f_k2f_reviewer_late_scope_holds_before_intent \
  goal_check_successor_is_atomic b5_f1_preflight_reasons b7_review_budget_reasons \
  --test-threads=1
```

An isolated archive restored the earlier Fix preflight in an ignored copy.
The mutation stopped during local dependency compilation because rustc could
not remove its temporary archive directories. No mutated test ran. Reusing
the Cargo target for that archive invalidated the worktree's local dependency
cache. The `cc1ab3af` focused test build then hit the same removal error with
and without formal permission. Formatting, diff checks and locked offline
workspace Clippy with `--all-targets -- -D warnings` passed at `cc1ab3af`.
Test and mutation logs are named `b04e7420-pipeline-admission*` and
`cc1ab3af-pipeline-admission*` under `.rrx/mvp/test-results/`. All files and
symlinks in the mutation copy were removed. The empty directory tree
`.rrx/mvp/i114-admission-mutation.gkWlqn` remains because removal was denied.

### Ready Task and Goal check claims

`5c196b28` adds one admitted claim operation. It reads a bounded page of
Running pipeline Goals, excludes Projects with a running or held run, and
selects the first unclaimed Task whose hard prerequisites have completed.
The claim transaction rechecks the Goal version, Project slot, prerequisites
and base commit. The first Task pins the Project base and writes a pending
Goal creation journal. Later Tasks use the settled Goal head. Once every
Task has completed, the claimant binds the first admitted test to the last
completed release. On `6463aadb`, the reader builds the blocked Task set
in one pass over the DAG edges for each candidate Goal.

The managed session compiled the current rrx library tests directly with
`rustc --test` and previously locked dependency archives. The two local
dependency crates and the toolchain and Cargo manifests matched `b04e7420`.
This avoids rebuilding the archives whose temporary-directory cleanup the
environment refuses. On clean `6463aadb`, these seven tests passed:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b9_claim_ b9_fix_preflight_waits_for_admission \
  f_k2f_reviewer_late_scope_holds_before_intent \
  b9_goal_status_reports_pipeline_hold goal_check_successor_is_atomic --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. The logs are `6463aadb-claim-rustc.log` and
`6463aadb-claim-clippy.log` under `.rrx/mvp/test-results/`.

Two separate archives of `20cb7adc` built with the same dependency artifacts.
Removing the hard-prerequisite check selected the dependent Task too early,
and restoring the old Fix preflight failed the contention assertion. Both
tests exited 101 at the expected assertion. The logs are
`20cb7adc-claim-dependency-mutation.log` and
`20cb7adc-fix-admission-mutation.log`. The mutations' files and symlinks were
removed. Empty directories `i114-rustc-mutation.D2c9LJ` and
`i114-rustc-mutation.2XrJPK` remain under `.rrx/mvp` because directory removal
was denied. Full `cargo test` remains pending.

The claim operation is implemented. The daemon's service loop still needs
the dispatch of existing run steps, initial Executor inputs and retained
custody before it can use the claim operation automatically.

### Daemon dispatch and retained process custody

On `bf8f4190cb7f548d2e131696c89700ea90b9e0c2` the qualified CLI pipeline
service selects a current-epoch step under `control_admission` and calls its
existing prepare, launch, adoption, round or release entry point. A Task's
first Executor input is rebuilt from its admitted scope and accepted Task
and Goal facts. The step stores the nonce and digest. Scope loss holds the
step before intent. The service stores one launched monitor and signals it
on matching Goal pause or cancel and on shutdown. A timed-out shutdown
leaves the monitor handle retained. The daemon binds its control endpoint
before enabling automatic dispatch.

On the clean checkpoint, the following direct build ran nine library tests
against the previously locked libraries and passed all nine:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b9_tick_ b9_claim_ b9_fix_preflight_waits_for_admission \
  f_k2f_reviewer_late_scope_holds_before_intent goal_check_successor_is_atomic \
  b9_goal_status_reports_pipeline_hold --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, formatting
and diff checks passed. The logs are `bf8f4190-tick-rustc.log` and
`bf8f4190-tick-clippy.log` under `.rrx/mvp/test-results/`. Removing the service
call to `pipeline_tick` in an isolated archive caused the expected timeout in
`b9_tick_advances_prepared_task`. See `bf8f4190-tick-wiring-mutation.log`.
The archive's files and mutation binary were removed. The empty directory
tree `.rrx/mvp/i114-rustc-mutation.1YK4UF` remains under the managed restriction.

The fixed Sol implementation-review runner was attempted after formal
permission at that clean SHA. Supervisor identity lookup failed at `ps`
with `Operation not permitted` and exit 3. The output contains the prompt
and empty streams, with no manifest, state, exit or review body. No child
was started. The 1343-byte prompt SHA256 is
`58ba24f425f9bcd0ab29bf9f85d99d4e5168261c4411958a0b4b61ccf515eb16`.
The 1455-byte Opus contract-review prompt SHA256 is
`440d0a916be81df46292a8a3960d8b4980ab4ffdaa9d63e7488df354f313d094`.
The same prerequisite prevented starting the second reviewer. Both reviews
are pending. Actual child-process E2E through the new loop, startup and
operator recovery, automatic retry, status availability and full local CI
also remain open.

### Startup takeover and automatic retry

`8cfae065` reconciles old ownership before the qualified daemon begins
dispatching. It transfers current run tails, open journals and provider waits
to the new epoch. A launching attempt becomes unknown, and a running process
without a retained monitor is held using the recorded launch, birth and
cookie observation. A matching orphan retains a PID observation and its
process slot. Startup can resume reconciliation after a partial initialization
without incrementing versions on rows already fenced in the same epoch.
On takeover, an unknown probe returns to waiting with backoff.

`026f19c5` schedules a new attempt from a certified interruption or limit.
Executor and Fix retries initialize the verified Task workspace. Reviewer
and Confirmer retries rebuild from the pinned diff. Prior attempt evidence
stays intact. A failed verification produces a held successor, and the
provider wait remains authoritative when a planned Agent can launch.

The clean `026f19c5` direct library build, using the unchanged locked dependency
archives, passed all 13 selected tests:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b9_retry_ b9_startup_ b9_tick_ b9_claim_ b9_fix_preflight_waits_for_admission \
  f_k2f_reviewer_late_scope_holds_before_intent goal_check_successor_is_atomic \
  b9_goal_status_reports_pipeline_hold --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, formatting
and diff checks passed. See `026f19c5-recovery-rustc.log` and
`026f19c5-recovery-clippy.log` in `.rrx/mvp/test-results/`.

The first pair of isolated mutation builds failed at linkage. Serial builds
with one codegen unit reached both expected assertions. Removing startup
reconciliation left the old-epoch launch in place. Removing the provider
wait predicate selected a planned retry too early. The logs are
`026f19c5-startup-mutation-serial.log` and
`026f19c5-provider-wait-mutation-serial.log`. Mutation source files and binaries
were removed. The managed session could not remove four empty directory trees
under `.rrx/mvp/` with suffixes `KahXXE`, `aR2mGC`, `GEcQ9m` and `dbriHK`.

### Goal resume and cancellation

`b694908c` enables a qualified pipeline daemon to resume an eligible Goal
using the policy accepted for that Goal. It recomputes the policy with the
current CLI pins and validates the admitted TestsProfile. The attention queue
and lifecycle request share the pipeline resume predicate. A replayed Pause
acknowledgement only signals custody if the Goal is still at that version.

`69e9f40f` includes cancelled runs in the normal service sweep. The sweep
waits for retained custody to finish and releases the Project slot when the
Store can safely abandon the run. Unknown custody keeps its process slot.
The sweep observes pending creation and release refs without issuing a new
ref update. Existing held journals can still require operator recovery.

On clean `69e9f40f`, ten focused tests passed in a direct library build using
the unchanged locked dependency artifacts:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b9_tick_ b9_goal_status_reports_pipeline_hold \
  c_s4d_attention_queue_derives_typed_items_and_operations \
  b9_startup_ b9_retry_ release_journal_reconciles_cancelled_goal --test-threads=1
```

The log `69e9f40f-lifecycle-focused.log` records the focused rerun of that
binary. Locked offline workspace Clippy with `--all-targets -- -D warnings`,
formatting and diff checks passed. The broader cancellation run recorded
ten passes and eight failures at fixture startup qualification. All eight
fixtures failed at the same point on baseline `026f19c5`. The earlier broad
Resume run passed 15 tests and failed to acquire a Native Driver in one
fixture, also reproduced on `026f19c5`. See `69e9f40f-lifecycle-rustc.log`,
`69e9f40f-lifecycle-clippy.log`, `b694908c-resume-rustc.log` and the
`026f19c5-*-baseline.log` files in `.rrx/mvp/test-results/`.

In an isolated archive, removing the accepted policy comparison failed the
pin-mismatch assertion. Removing cancelled runs from the selector timed out
at the cancellation assertion. `69e9f40f-lifecycle-mutation.log` records both
failures. Mutation files and binaries were removed. The empty directory tree
`.rrx/mvp/i114-rustc-mutation.tbxbccq4` remains because directory removal is
denied in the managed session.

### Operator recovery and its read surface

`f8c049f4` connects `rrx pipeline recover` to same-UID daemon ingress. A
committed request can be replayed by its request ID before awaiting the
admission lock. An uncommitted request rechecks the run, step and wait
versions under that lock. Retry verifies Task binding before initializing an
owned workspace. Recovery reconnects only to the registered Git repository,
checks the journal ref and uses the existing transactional recovery writer.
Matching processes or incomplete discovery refuse recovery. The response
contains a fixed refusal category and at most 16 observed PIDs.

`829d8faf` gives Goal checks and Task runs the same typed status projection.
A held run shows the exact latest attempt and versions needed by the
recovery command. The wait version is available in the cursor even for a
clear wait row. The optional projections and the recovery action use
control protocol 6. A stopped service's eligible older descriptor can
still be replaced by a matching local daemon and CLI.

On clean `829d8faf`, the direct library build against unchanged locked
dependencies passed 14 tests in the focused cohort:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b10_recovery_control_scope_and_replay b10_recovery_cursor_ b9_tick_ \
  b9_startup_ b9_retry_ b9_goal_status_reports_pipeline_hold \
  release_retry_reuses_pending_journal release_journal_reconciles_cancelled_goal \
  goal_check_successor_is_atomic status_scopes_rows_and_omits_raw_bodies --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. The broader run included seven control endpoint
tests, all refused at socket setup here. Formal local execution returned the
same result, and all seven also failed at setup on protocol-5 baseline
`eff3c758`. See `829d8faf-recovery-status-{rustc,focused,clippy,endpoint-host}.log`
and `eff3c758-protocol5-endpoint-baseline.log` under `.rrx/mvp/test-results/`.

On `eff3c758`, the CLI parser test passed in a direct build using the archive
emitted before Cargo refused temporary-directory cleanup. The pure
control/recovery cohort also passed 12 tests. An isolated mutation removing
the early replay lookup hit the expected timeout while the admission lock
was held. The mutation's files and binary were removed. The managed session
left the empty directory tree `.rrx/mvp/i114-rustc-mutation.d__8ctj3`.
The host-only recovery test `b10_recovery_control_retries_prepare` stopped
at Git fixture setup (`Git group cleanup unconfirmed`) in both execution
modes, before it could exercise recovery. Logs are
`eff3c758-recover-cli-parser.log`, `eff3c758-recover-rustc.log`,
`eff3c758-recovery-replay-mutation.log` and
`eff3c758-recover-prepare-host.log`.

The installed CLI probes reported `codex-cli 0.171.0` and
`2.1.332 (Claude Code)`. Both are outside the current exact wire-profile
table. Qualification of those profiles requires real output observations
under the existing owner-run conditions. Independent review remains pending
because the session refuses the runner's `ps` prerequisite. Native macOS
multi-Task acceptance, real Git reconciliation of cancelled prepare/release
through the service, remaining status and event work, and full local CI
remain open.

### Goal dispatch readiness and completion observation

`3cde3775` connects Goal status and the attention queue to the daemon's
qualified automatic pipeline service. A Running Goal can report
`pipeline_active`. Held work, provider waits, a stopped sweep, unsupported
configured CLI wire profiles, and an execution-mode mismatch have separate
read outcomes. The unsupported-wire observation does not add pins to the
classifier. A nonterminal pipeline Goal needing attention appears in the
queue even if its stored Goal state is Running.

The same Goal read snapshot includes the intended ref, the last applied
journal head, and the scoped completion receipt. `rrx events` recognizes the
fixed pipeline hold, abandon, takeover and completion kinds without exposing
their stored bodies. The control wire uses protocol 7; existing live
clients must match the daemon protocol.

On clean `9243db84`, 16 focused tests passed in a direct library build
against the unchanged locked dependencies:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  b9_status_ b9_goal_status_reports_pipeline_hold b10_recovery_ \
  b9_tick_ b9_startup_ b9_retry_ pipeline::status::tests \
  c_s4d_attention_queue_derives_typed_items_and_operations \
  goal_check_successor_is_atomic --skip b10_recovery_control_retries_prepare --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. The first Clippy run found that the added Goal
status enlarged the control response enum. `9243db84` boxes the optional
Goal pipeline payload with unchanged wire shape. Logs are
`9243db84-goal-readiness-{rustc,clippy}.log` in `.rrx/mvp/test-results/`.
An isolated mutation that suppressed publication of automatic dispatch
failed at the active dispatch assertion. See
`9243db84-dispatch-readiness-mutation.log`. The mutation's source files and
binary were removed. The empty tree `.rrx/mvp/i114-rustc-mutation.wox3ywnf`
remains due to the managed directory-removal restriction.

Native endpoint/Git verification and independent review remain pending.
The current session still refuses `/bin/ps`. The installed CLI versions
need real output observations before the Issue-to-PR run. GitHub Issues #13,
#16 and #115 remain open, including PR and CI integration, the macOS Pilot,
and full MVP dogfood acceptance.

### PR preparation from completed Goal evidence

`17b6b0de` adds `rrx pipeline pr-plan` on control protocol 8. The daemon
checks the Issue link, Project and Goal versions, completion receipt,
ordered Goal checks, Task release approvals, registered Git origin and
verified head before rendering a draft. `dc579d04` uses the exact adopted
review and applied journal recorded by each Task's release approval. It
also corrects the Goal-check fixture to use the actual released head.

On clean `dc579d04683678b4e73a15776b4534284cd136ec`, the complete focused
cohort passed 12 tests in a direct library build against unchanged locked
dependencies:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py \
  pr_plan_ goal_check_ release_intent_ release_journal_ \
  b9_status_reports_dispatch_and_completion b10_recovery_cursor_ --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. Cargo emitted managed incremental-directory cleanup
warnings. The first run on `17b6b0de` had 11 passes and one failure from the
fixture's stale base. Logs are `dc579d04-pr-plan-{rustc,clippy}.log` and
`17b6b0de-pr-plan-rustc.log` under `.rrx/mvp/test-results/`.

In an isolated archive, removing the exact Issue-link comparison made the
wrong-Issue case fail as expected. See
`dc579d04-pr-plan-issue-binding-mutation.log`. The mutation's source files and
binary were removed. The managed session retained only empty directories
under `.rrx/mvp/i114-rustc-mutation.pq2o6j45`.

The positive path through native Git and the independent Sol/Opus review
remain pending. The session refuses the review runner's process check.
This change prepares the local draft. Persisted publication intent, remote
branch/PR reconciliation, and CI observation remain open for Issue #13.

### Durable PR publication authorization

`cc0af6ab` adds `rrx pipeline pr-authorize` and includes the plan digest in
`rrx pipeline pr-plan` output. The daemon records the exact approved source,
base, head and digest after rechecking the Goal completion in its write
transaction. Replaying that approval returns the original receipt. Conflicting
approvals and SQL replacement of an existing receipt fail. Control protocol 9
supports the new command. Schema 14 adds the intent table and preserves
existing state on upgrades.

On clean `cc0af6ab237cf9ac26ca7921c7696b7a12d3011c`, a direct library build
against unchanged locked dependencies and a focused run of that binary
passed 42 tests with two existing ignored cases. The run included the v13
upgrade and forced rollback, legacy writer fencing, PR scope and digest
checks, intent replay, and Goal release verification:

```sh
.rrx/mvp/test-results/cc0af6ab-rrx-cached-deps pr_plan_ b2_upgrade_ \
  b2_rollback_ read_index_tests schema_upgrade pre_open_legacy_writer \
  schema_tests:: goal_check_ release_journal_ --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. The first run also attempted
`f_k4_tests_profile_integrity`, which stopped during native startup
qualification on both the new build and baseline `dc579d04`. Logs are
`cc0af6ab-pr-intent-{rustc,focused,clippy}.log` and
`dc579d04-pr-intent-baseline-profile.log` under `.rrx/mvp/test-results/`.

In an isolated archive, removing the digest comparison gave an approval
receipt for a changed base and the regression test failed as expected. See
`cc0af6ab-pr-intent-digest-mutation.log`. The mutation files and binary were
removed. The managed session retained empty directories under
`.rrx/mvp/i114-rustc-mutation.kpalqkhn`.

The authorization is local. GitHub dispatch and reconciliation, CI
observation, native macOS acceptance, and independent review remain open.
The session still refuses the process check required by the review runner.

### GitHub PR and commit check observation

`f4e26efb` adds `rrx pipeline pr-status` with the exact approved source
and plan SHA-256. When the runtime-global `[pipeline].github_cli` is
configured, the daemon runs a bounded GitHub GraphQL query for the Issue,
remote base, Goal branch, matching PR, and the approved commit's checks.
Forked PRs, repository identity mismatches, ambiguous
matches, wrong heads, and partial query results are refused. Missing refs,
changed refs, no checks and observed check outcomes have separate values.
Control protocol 10 carries the observation. The Store schema is unchanged.

On clean `f4e26efb43402c62a62dde2554a2ddb805c5faaf`, 15 tests passed in
a direct library build against unchanged locked dependencies:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py pr_status_ pr_plan_ \
  b2_upgrade_v13_publication config::pipeline::tests cli::transport::tests --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`,
format and diff checks passed. Logs are
`f4e26efb-pr-status-{rustc,clippy}.log` under `.rrx/mvp/test-results/`.
An isolated mutation replacing exact PR head equality with SHA syntax
validation caused the wrong-commit test to fail. See
`f4e26efb-pr-status-head-mutation.log`. The mutation files and binary
were removed. The managed session retained empty directories under
`.rrx/mvp/i114-rustc-mutation.vrymhljh`.

The response tests used synthetic GitHub data. The managed session refused
access to the host GitHub CLI configuration before the CLI could run a
query. Live GitHub verification, remote branch publication and PR creation,
independent review and macOS Pilot acceptance remain open.

### Draft PR submission and reconciliation

`b2583a48` adds `rrx pipeline pr-create` for an approved Goal whose
branch is already present at the exact head in a private GitHub repository.
The daemon revalidates the local plan and remote refs, then records one
immutable dispatch in schema 15 before it sends the draft mutation.
An independent read checks the original GitHub repository, the PR head,
the linked Issue and the per-attempt marker. Repeating the command
reconciles the existing dispatch. Control protocol 11 carries the command
and indicates whether submission was recorded.

On clean `b2583a48e7068c4f29b9e68bcb10c44c2ff82823`, a direct library
build against unchanged locked dependencies passed 27 tests. The cohort
covered the v14 upgrade and rollback, immutable dispatch retention after
reopening, duplicate dispatch refusal, remote preflight, PR reconciliation,
and the existing observation and approval paths:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py pr_create_ pr_status_ pr_plan_ \
  b2_upgrade_ b2_rollback_ read_index_tests cli::transport::tests --test-threads=1
```

Locked offline workspace Clippy with `--all-targets -- -D warnings`, format
and diff checks passed. Logs are `b2583a48-pr-create-{rustc,clippy}.log` in
`.rrx/mvp/test-results/`. Removing the attempt-marker comparison in an
isolated archive made the unrelated PR case fail. The mutation log is
`b2583a48-pr-create-marker-mutation.log`. The mutation's files and binary
were removed. The managed session retained empty directories under
`.rrx/mvp/i114-rustc-mutation.59501lts`.

The GitHub tests used synthetic responses. No live branch or PR was changed.
Managed GitHub CLI access and the independent review process prerequisites
remain unavailable here. Publishing the remote Goal branch and exercising
the full flow on a macOS Pilot Project remain open.

### Create-only publication of the Goal branch

`f6db196c` adds `rrx pipeline pr-push`. The runtime verifies the
approved SHA and new Git objects, checks the exact remote base, records the
GitHub repository identity, and submits a create-only refspec from an
isolated bare repository. A new observation binds the result to the
recorded destination and head. The branch and draft dispatches must agree
on their GitHub repository ID. Schema 16 adds the branch dispatch table
and control protocol 12 exposes the command and its recorded state.

`4a56ad76` reuses the existing Git object hash implementation after the
initial build exposed the SHA-1 digest formatting mismatch. `6349c053`
uses the project spawn-hygiene boundary for the isolated Git fixture.

On clean `6349c053d1fb6e438c229ce5a0c365219b78aa37`, a direct library
build against unchanged locked dependencies passed 31 tests:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py pr_push_ pr_create_ \
  pr_status_ pr_plan_ b2_upgrade_ b2_rollback_ read_index_tests \
  cli::transport::tests --test-threads=1
```

Apple Git 2.54.0 created the exact ref in an isolated local remote and
refused an attempted fast-forward of that ref while preserving its original
head. The focused cohort also covered raw object verification, attempts
with an uncertain outcome, destination agreement, schema 15 migration and
rollback, and the PR approval, draft and check paths. The empty expected
lease syntax is documented by [Git](https://git-scm.com/docs/git-push).

Locked offline workspace Clippy with `--all-targets -- -D warnings`,
format and diff checks passed. Logs are
`6349c053-pr-push-{rustc,clippy}.log` in `.rrx/mvp/test-results/`.
Removing the creation lease in an isolated archive allowed the
fast-forward and made the regression test fail. Its files and binary were
removed. The managed session retained empty directories under
`.rrx/mvp/i114-rustc-mutation.8zd0w2tn`. See
`6349c053-pr-push-lease-mutation.log`.

The fixture exercised actual local Git. GitHub responses in the focused
tests were synthetic. The authenticated HTTPS push, draft creation, and CI
observation still need a macOS Pilot run against an authorized private test
repository. Independent review and the Pilot and full MVP acceptance
remain open.

### Structured GitHub Issue intake

`4cac56b7` adds `rrx pipeline issue-create` for STANDARD and STRICT
requests. It validates and scans the structured specification, binds it
to the registered private GitHub repository, and records one dispatch
before the GitHub mutation. The receipt supplies the canonical Issue URL
for the Goal plan's `source_refs`. A replay with a recorded receipt is
read-only. After a lost response, the supplied Issue number must match
the recorded repository, request marker and original content before the
daemon can settle the dispatch. Schema 17 retains that evidence and
control protocol 13 carries the command.

On clean `4cac56b7d9bbcaa0cf50d04fbcc91999315439bf`, a direct library
build against unchanged locked dependencies passed 35 tests:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py pipeline_issue_ pr_push_ \
  pr_create_ pr_status_ pr_plan_ b2_upgrade_ b2_rollback_ read_index_tests \
  cli::transport::tests --test-threads=1
```

The tests cover Issue content boundaries, reopening the database after a
recorded submission, duplicate refusal, wrong repository and request
marker refusal, v16 upgrade and rollback, and existing PR publication
behavior. Locked offline workspace Clippy with `--all-targets -- -D warnings`,
format and diff checks passed. Logs are
`4cac56b7-issue-intake-{rustc,clippy}.log` in `.rrx/mvp/test-results/`.

Replacing exact body verification with presence checking in an isolated
archive made the wrong-marker case fail. The mutation files and binary
were removed. Empty directories under
`.rrx/mvp/i114-rustc-mutation.ppgcv2ky` remain under the managed
directory-removal restriction. See `4cac56b7-issue-intake-marker-mutation.log`.

GitHub responses were synthetic. This session still refuses the review
runner's process lookup. Installed CLI probes returned `codex-cli 0.171.0`
and `2.1.332 (Claude Code)`, which still require real wire-profile
qualification. The authorized private GitHub run, independent review,
and the macOS Pilot and full MVP acceptance remain open.

### CI verification for the approved PR

`b98c0bbd` adds `rrx pipeline pr-check` in control protocol 14.
The command requires a recorded open or draft PR and exact approved base
and head refs. It binds the latest run of the selected workflow to the
approved repository, PR and commit. A passing report requires both the
workflow's success conclusion and GitHub's exact-head check rollup.
Pending, failed or unlinked results exit nonzero. The optional wait
repeats read-only observations. [GitHub's workflow runs API](https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-workflow)

On clean `b98c0bbd8fc1a06d325e509a43017f353b73c924`, a direct library
build against unchanged locked dependencies passed 19 tests:

```sh
python3 -I .rrx/mvp/run-rrx-lib-with-cached-deps.py pr_check_ pipeline_issue_ \
  pr_push_ pr_create_ pr_status_ pr_plan_ cli::transport::tests \
  b2_upgrade_v16_issue_dispatch --test-threads=1
```

The cohort covers latest-run precedence, successful and pending
conclusions, wrong PRs, heads, bases and workflows, absent PR links,
truncation, and the existing publication stages. Locked offline workspace
Clippy with `--all-targets -- -D warnings`, format and diff checks passed.
Removing the PR-number comparison in an isolated archive made the
foreign-PR test fail. Its files and binary were removed. The managed
session retained empty directories under `.rrx/mvp/i114-rustc-mutation.ezln5dqc`.

The standard locked offline CLI build stopped on archive temporary-directory
removal in the managed session. A direct link against the emitted rrx
archive and the cached locked dependencies exercised actual CLI help
and refusal of a wait above 1800 seconds. These results are in
`b98c0bbd-pr-check-{rustc,clippy,build,cli,number-mutation}.log` under
`.rrx/mvp/test-results/`.

The GitHub responses were synthetic. The command still needs a live run
with the approved private Pilot repository and current CLI wire profiles.
Independent review, the full local build and the Pilot and full MVP
acceptance remain open.

### Current CLI evidence and version checks for the owner pass

The installed Codex CLI `0.171.0` and Claude Code `2.1.332` advertise all
pipeline flags. Claude accepts an empty `--setting-sources` value and
rejects an invalid one. Existing host review manifests identify those same
versions. The Sol run on `7253d4c5` exited zero with one completed JSONL turn
and a nonempty last-message file. The Opus run on `ca5067df` exited zero
with a JSON success envelope. Its launch did not request `--json-schema` and
the result did not contain a structured output object. These observations
cover the review launchers. The subprocess pipeline's exact production
arguments, custody, result classification and adoption still need a real
pass. No wire pin was added. The local summary contains structural checks
only, in `6f1ab1ae-real-cli-structural-evidence.json`.

`6f1ab1ae` makes `scripts/real-cli-pass.sh` record both version banners
before building, immediately before the pass, and after it. A change during
the build stops before any model call. A changed, empty or unavailable
version banner after the pass makes `post-run-check.txt` fail. The worktree
check must itself succeed before either build or launch. A successful
post-run check establishes version and worktree stability. The existing
`summary.json` and exit status report whether the production steps passed.

On clean `6f1ab1aea13100a1a5476e5d62a5708d4e02bc31`, `bash -n`, `git diff
HEAD^ HEAD --check` and nine isolated shell fixture cases passed. The cases
covered stable banners, drift before and after launch, failed and empty
post-run probes, propagation of a failed harness, two Git status failures,
and owner cancellation. Removing the post-run equality check in an
isolated copy changed post-run drift from an expected failure to a false
pass. The logs are `6f1ab1ae-real-cli-version-{fences,mutation}.log`. Fixture
files were removed. Empty directories under
`.rrx/mvp/test-results/i114-real-cli-version-fixture.w5vdmejc` and
`.rrx/mvp/test-results/i114-version-mutation.fq4jpepi` remain under the
managed directory-removal restriction.

The authenticated owner pass still requires the isolated terminal and
dedicated Codex home described in [the owner procedure](issue-106-b7.md).
Use the installed versions for observation. An unmapped Codex result can
stop the pass before Reviewer starts. Its measured shape informs the next
exact-pin decision. Keep acceptance open until both roles pass under the
owner conditions and finish the independent review.

### Pilot operator path and the Stage 1 capacity boundary

`511fd825` extends the [Stage 1 runbook](../issue-106-stage1-runbook.md#one-project-macos-pilot)
with one complete operator sequence: configure the daemon, register the
repository, admit its tests, accept an Issue-bound Goal, and preview and
authorize publication before pushing a Goal branch and observing draft PR and
CI results. The examples use a private test repository and a narrow Task.

A direct CLI built from `ee79b1a0` against the locked dependency artifacts
exercised the examples with an isolated Git repository and state database at
clean `511fd825`. The Rust sources and locked build inputs match both
revisions. Eight shell snippets passed Bash and Zsh parsing. The documented
config passed `config-check`, and the compiled CLI registered the repository
offline and returned its exact base and Project version. Eleven documented
control invocations parsed their arguments and inputs and reached the
expected absent-daemon refusal. No providers, live daemon, or GitHub writes
were used for this smoke test.

Six Store tests passed on the same Rust sources for dependency order,
base binding, Goal-check succession, held-state reporting, scoped reads
and the occupied-slot index. See `ee79b1a0-pilot-cli-build.log` and
`511fd825-pilot-{runbook-smoke,store-cohort}.log`. Direct linking used the
archive emitted before the managed session refused removal of its scratch
directory. The temporary archive, binary and fixture files were removed.
The managed directory-removal restriction retained empty scratch directories.

Stage 1 cannot prove concurrent process execution across Projects in one
daemon. The selector and transactional launch admission both use the
daemon-global occupied-slot predicate. The SQL transition guard enforces it
across runs, including a launched step with unconfirmed death.
[The Stage 1 capacity contract](../design/issue-106-design.md#26-容量と-provider-の上限)
assigns parallel steps and shared provider capacity to Stage 2. Separate
daemons under the same macOS UID would still share the process-reading
boundary and do not establish credential isolation. A parallel acceptance
run needs evidence of distinct execution and credential ownership, and of
continuation in other Projects when one Project loses or cancels an
attempt. The single-Project live run, independent review and the parallel
acceptance gates remain open.
