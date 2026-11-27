# Issue 117 design: local development cockpit

| Item | Value |
| --- | --- |
| Requirements | `doc/requirements/issue-117-cockpit-requirements.md` (RC1–RC6, AC1–AC19); product requirement §4.1a |
| Baseline | `ba268e5720c6148d408e1ae9ba1f98bde823bbcd` |
| Status | Design. This file is the single tracked source for Issue 117 and its children #118–#123. Earlier draft rounds were untracked review material and are not normative |
| Verification state | **Nothing has been run on a real tmux, Ghostty or Chrome.** Every terminal and browser behaviour in this file is a condition to be proven (§18.3–§18.4). Observed on the development Mac (observation only, not a qualification): tmux 3.8, Ghostty 1.4.0 |

Normative words are MUST / MUST NOT. "Cockpit" is the new loopback process
`rrx cockpit serve`. "rrxd" is the existing runtime service. File paths are
relative to the repository root; `crates/rrx/src/` is abbreviated `src/`.

---

## 1. Decisions

| # | Decision |
| --- | --- |
| D1 | The cockpit is a separate same-UID client process of rrxd, in the same `rrx` binary. It listens only on `127.0.0.1`. rrxd binds no AF_INET/AF_INET6 socket (Q1) |
| D2 | The cockpit reads rrxd only through three new pure, paged readers: `CockpitProjects`, `CockpitGoals`, `CockpitTasks` (§5). It does not reuse `ProjectList`, `ProjectStatus`, `ProjectGoals`, `GoalTasks`, `TaskSessions`, `AttentionQueue`, `ResolveProject` or `GoalStatus` (§5.1) |
| D3 | Waits are derived inside `CockpitTasks`, in the same read transaction as the Task row, and cross the wire only as value-free classes and reasons (§5.7) |
| D4 | Model is `unavailable` (Q2). PR details are `unavailable` (Q3). No provider events for external sessions (Q4). Delivery record is a memory ring only (Q5). Limits are start values (Q6, §15) |
| D5 | tmux is reached only by one-shot `tmux -N -S <socket>` command clients. No attach, no control mode, no server start. A server receives any command only after admission (§10.2) |
| D6 | Every content-bearing tmux command is one server-side guarded `if-shell -F` command (§10.6) |
| D7 | Browser authority (view session, input grant) is cockpit-local and never becomes rrxd authority. One authority lock orders every check-and-commit against every invalidation; it is never held across subprocess I/O (§9.5) |
| D8 | Bindings are mutated only from the local CLI, with compare-and-set on record id and version (§7) |
| D9 | Shipped proven-version lists for tmux and Ghostty start empty. A version enters only with a recorded qualification (§18.3, B4) |
| D10 | When unsure, the cockpit shows `unknown` with a typed reason. It never shows "no wait", "linked" or "delivered" without a source |

## 2. Invariants

| ID | Invariant |
| --- | --- |
| I1 | rrxd is the only authority for Project, Goal and Task state. The cockpit never writes the Store and holds no authoritative state |
| I2 | A discovered terminal stays externally owned. Nothing in the cockpit or rrxd launches, attaches to, resumes, stops, signals, kills or settles it, or starts a tmux server |
| I3 | Nothing in the cockpit can mint Task, Session, Driver or Workflow authority |
| I4 | rrxd binds no AF_INET/AF_INET6 socket. Only the cockpit listens, on `127.0.0.1` |
| I5 | No credential, environment value, token, native ref, `max_tasks` value, operation candidate, Record or audit data is returned to the cockpit or the browser |
| I6 | Input comes only from an explicit operator action in a granted pane view. Discovery, viewing, binding and reconnect never grant input |
| I7 | No browser request carries tmux command text, shell text, AppleScript text, a socket path, a pane ID, an executable path or an rrxd `ControlAction` |
| I8 | A delivery is refused before dispatch, dispatched once, or `unknown`. An `unknown` delivery is never replayed |
| I9 | Every cockpit rrxd read has a constant upper bound on index rows examined, bodies decoded and decoded bytes, independent of Store size (§5.9) |

## 3. Architecture

```text
 Chrome tab ──HTTP POST / WS──▶ rrx cockpit serve (same UID, 127.0.0.1:<port> only)
   origin http://127.0.0.1:<port>     │ rrxd client: one Unix connection per request (§6.1)
                                      │ tmux: one-shot `tmux -N -S <sock>` command clients (§10)
                                      │ Ghostty: two embedded osascript files (§12)
                                      │ Git: bounded read-only rev-parse / rev-list (§8.2)
 rrx cockpit open|sessions|revoke|bind|unbind ──cockpit private Unix socket, peer UID──┘
```

`rrx cockpit serve` runs in the foreground and never starts rrxd. If rrxd is
absent or unavailable (§6.1), the dashboard shows the typed state and still
lists admitted terminals, ungrouped and without binding operations. A cockpit
crash cannot affect rrxd epochs or ownership (issue-81 R3.1).

New code lives under `src/cockpit/`. rrxd-side additions live in
`src/runtime/control/cockpit.rs` (wire types) and `src/state/runtime/cockpit.rs`
(Store readers).

## 4. Authority separation

| Authority | Held by | Grants | Never grants |
| --- | --- | --- | --- |
| View session | A tab that exchanged a CLI-issued launch code | Overview, one pane snapshot stream per WS, Ghostty discover/focus | Input, bindings, any rrxd write |
| Input-eligible session | A tab opened with `rrx cockpit open --allow-input` | May create a per-connection grant by an explicit click (§9.5) | Bindings, rrxd writes |
| Input grant | One WS connection + one exact pane identity + one grant id | Guarded delivery to that pane only | Anything after the connection closes, the identity changes, the grant is replaced, expires or is revoked |
| Local CLI operator | Same UID on the cockpit socket | Issue/revoke browser sessions; set/clear bindings | Input; grants |
| rrxd ownership | rrxd and its existing proofs | Task/Session/Driver lifecycle | Nothing in the cockpit touches it |

The binding write (§7) is the only rrxd write the cockpit makes, and only as a
relay of a CLI request.

---

## 5. rrxd read projection

### 5.1 Existing readers and why the cockpit does not call them

| Reader | Fact at baseline | Consequence |
| --- | --- | --- |
| `ProjectList`, `ProjectStatus` | Run `project_preflight` and `reconcile_one`, which can commit `ProjectState::Blocked` (`src/runtime/project_control.rs:452–559`) | Not called: polling would run Git and write |
| `ProjectGoals` | Correlated `count(*)` of every Goal's Tasks with no limit (`src/state/runtime/read.rs:692`); one body/index mismatch rejects the whole page (`read.rs:203–209`) | Not called: per-request work grows with Task count |
| `GoalTasks` | Decodes the whole Goal inventory per page through `scoped_tasks`, which counts and sums every row before refusing (`src/state/runtime/goals.rs:318–362`) | Not called |
| `AttentionQueue` | Counts each Goal's Tasks without limit (`read.rs:596–600`); always evaluates the first Goal regardless of `ATTENTION_TASKS` (`read.rs:601`); calls `scoped_tasks` per Goal (`read.rs:843`); returns `ProjectLimitUnsupported { stored }` and operation candidates (`read.rs:793–801`, `:877–878`); an `Item` cursor is a position inside one Goal (`read.rs:579–623`) | Not called: unbounded work, private values, and partial-Goal cursors |
| `TaskSessions` | Session registration and updates do not change the Task version (`src/state/execution/sessions.rs:4`, `:214`), so a sweep cannot detect a changed Session list | Not called. The dashboard does not list rrxd-owned Sessions in this version |

These readers, their DTOs and their tests stay unchanged (AC1).

### 5.2 Wire types (`src/runtime/control/cockpit.rs`)

All types are `#[serde(deny_unknown_fields)]`; enums are `snake_case`.

```rust
// ControlAction (new)
CockpitProjects { after: Option<CockpitProjectCursor>, maximum: usize }
CockpitGoals    { project: ProjectId, after: Option<CockpitGoalCursor>, maximum: usize }
CockpitTasks    { project: ProjectId, goal: GoalId,
                  after: Option<CockpitTaskCursor>, maximum: usize }

pub struct CockpitProjectCursor { epoch: u64, after: ProjectId }
pub struct CockpitGoalCursor    { epoch: u64, after: GoalId }
pub struct CockpitTaskCursor    { epoch: u64, goal_version: u64, after: TaskId }

// ControlResponse (new)
CockpitProjectPage { epoch: u64, rows: Vec<CockpitProjectRow>, next: Option<CockpitProjectCursor> }
CockpitGoalPage    { project: ProjectId, epoch: u64, rows: Vec<CockpitGoalRow>,
                     next: Option<CockpitGoalCursor> }
CockpitTaskPage    { project: ProjectId, goal: GoalId, epoch: u64, goal_version: u64,
                     header: CockpitGoalHeader, rows: Vec<CockpitTaskRow>,
                     next: Option<CockpitTaskCursor> }

// UnavailableReason (new)
ReadScopeChanged      // cursor epoch or goal_version is not current

#[serde(tag = "is")]
pub enum Shown<T> { Value { value: T }, Absent, Withheld { reason: Withheld } }
pub enum Withheld { TooLarge, Invalid }

pub struct CockpitProjectRow { id: ProjectId, version: u64, body: Shown<CockpitProjectFields> }
pub struct CockpitProjectFields {
    name: Shown<String>, state: ProjectState,
    blocked_reason: Option<String>,          // `public_reason` form only (src/project.rs:179)
    root: Shown<PathBuf>, worktree_root: Shown<PathBuf>,
    base_branch: Shown<String>,
    repository: Shown<CockpitRepositoryIdentity>,
    updated_at: i64,
}
pub struct CockpitRepositoryIdentity { common_dir: PathBuf, base_root_commits: Vec<String> }

pub struct CockpitGoalRow { id: GoalId, version: u64, body: Shown<CockpitGoalFields> }
pub struct CockpitGoalFields { title: Shown<String>, state: GoalState, accepted: bool, updated_at: i64 }

pub enum CockpitGoalHeader {
    Readable { state: GoalState, accepted: bool, pipeline: bool, wait: CockpitWait },
    Unreadable { reason: Withheld },
}
pub struct CockpitTaskRow { id: TaskId, version: u64, body: Shown<CockpitTaskFields> }
pub struct CockpitTaskFields {
    stored_state: TaskState,
    effective: CockpitEffective,
    wait: CockpitWait,
    phase: Shown<String>, title: Shown<String>, issue: Option<u64>,
    worktree: Shown<PathBuf>, branch: Shown<String>, updated_at: i64,
}
pub enum CockpitEffective { State { state: TaskState }, Unknown { reason: CockpitWaitReason } }
pub struct CockpitWait { class: CockpitWaitClass, reasons: Vec<CockpitWaitReason> }  // ≤ COCKPIT_WAIT_REASONS
pub enum CockpitWaitClass { WaitingForHuman, WaitingSystem, Unknown, None }
pub enum CockpitWaitReason {
    GoalWaitingHuman, TaskWaitingHuman, TaskWaitingApproval, PipelineHeld,
    QuotaWait, CapacityWait, WorkflowWait, GoalPaused, GoalBlocked, GoalWithoutTasks,
    ProjectLimitUnsupported, Unavailable { reason: UnavailableReason }, StoredUnqualified,
    GoalUnreadable, ProjectUnreadable, GoalNotAccepted, PipelineStageNotProjected,
}
```

`Absent` means the stored value is null. `Withheld` means a stored value exists
and is not shown; no part of it is echoed. `CockpitWaitReason` carries no stored
value: no `max_tasks`, `next_due`, detail text or operation.

### 5.3 Common reader algorithm

All three readers are explicit arms in `Runtime::handle_read`
(`src/runtime/control.rs:755–827`), run synchronously under the short Store lock
like the existing S4 readers, and follow these steps:

1. `maximum` MUST be in `1..=COCKPIT_PAGE_MAXIMUM`; otherwise the existing
   untyped refusal (`Rejected`).
2. Open `unchecked_transaction`, call `owner_current(&tx, ingress)`
   (`src/state/runtime/goals.rs:17`), end with the existing `finish`
   (`read.rs:134–137`).
3. Validate the cursor before any row is read: `cursor.epoch` MUST equal the
   ingress epoch, and for `CockpitTasks` `cursor.goal_version` MUST equal the
   Goal's current version; otherwise `Unavailable{ReadScopeChanged}`. The
   cursor's `after` row MUST exist in the scope (Removed rows included, since
   removal is soft); otherwise `Unavailable{ReadCursorInvalid}`.
4. **Scan.** Read at most `maximum + 1` rows by keyset seek, selecting only
   `id`, `version`, the index columns and `length(CAST(body AS BLOB))`. No body
   column is selected in the scan.
5. **Decode plan.** Walk the first `maximum` scanned rows in order. A row whose
   length exceeds its per-kind cap is `Withheld(TooLarge)` and is not read.
   Otherwise it is admitted while the page's decoded bytes stay within
   `COCKPIT_PAGE_DECODE_BYTES`. Every per-kind cap is ≤ the budget, so the first
   row of a page is always admitted. The first row that does not fit the budget
   ends this page; it is not consumed.
6. **Fetch and decode** admitted bodies by primary key with the existing
   `decode` (`src/state/mod.rs:2221`, serde into the stored type). The stored
   types are `deny_unknown_fields` (`src/domain.rs:152`, `:250`, `:300`).
   Decode failure, a duplicate key, a type mismatch, or a body identity field
   (`id`, `project_id`, `goal_id`, `version`, `issue`) that differs from the
   index column → `Withheld(Invalid)` for the whole body.
7. **Pack and finalise in one walk.** For each consumed row in order: a filtered
   row (a decoded `Removed` Project) is final and the cursor moves to it; a
   returned row (including a `Withheld` row with index `id`/`version`) is added
   only if the page still fits `READ_PAGE_BYTES` (`read.rs:22`), and then the
   cursor moves to it. The first row that does not fit ends the page unconsumed.
8. `next = Some(cursor)` when the page ended early (decode budget or byte fit),
   or when the lookahead row exists; otherwise `None`. The lookahead row is never
   consumed. A page can contain zero rows with `next` present (a run of
   `Removed` rows); the cursor then still advances past those rows. If `next`
   would be required but no row was finalised, the reader MUST return
   `Unavailable{ReadProjectionTooLarge}` instead of a page without progress
   (unreachable by T-A-BOUND, kept as a guard).

This replaces the existing `pack` helper (`read.rs:46–65`) for the cockpit
readers only, because `pack` returns a prefix and gives no "last final row".

### 5.4 `CockpitProjects`

- Scan: `SELECT id, version, length(CAST(body AS BLOB)) FROM projects WHERE id > ?1 ORDER BY id LIMIT ?2`
  (`?1` = cursor `after` or `''`). Primary-key seek, no join.
- Per-kind cap `COCKPIT_PROJECT_BODY_BYTES`. The Project writer has no body
  bound (`src/state/mod.rs:500–513`), so oversized rows exist in principle.
- A decoded `Removed` Project is filtered (step 7). A `Withheld` Project is
  returned with its `id`/`version` only; its state is unknown, so the sweep
  MUST NOT read its Goals (§6.3) and the UI lists it as an unreadable Project.
- `blocked_reason` goes through `public_reason`. `config_ref`, `rule_refs`,
  `environment_refs`, `max_tasks`, `created_at` are not projected.
- `repository_identity` is decoded with the `(PathBuf, Vec<String>)` shape used
  by `git::namespace` (`src/git.rs:459–461`), never recomputed. A non-absolute
  path, an empty, unsorted or over-`COCKPIT_ROOT_COMMITS` list, or a commit
  outside `[0-9a-f]{40}|[0-9a-f]{64}` → `repository: Withheld(Invalid)`.
- Field bounds: `name` ≤ `COCKPIT_NAME_BYTES`; paths absolute, UTF-8,
  ≤ `COCKPIT_PATH_BYTES`; `base_branch` ≤ `COCKPIT_BRANCH_BYTES` with no C0/DEL.
  One failing field is withheld alone.

### 5.5 `CockpitGoals`

- Scope check: the Project exists (existing untyped refusal otherwise, like
  `ProjectGoals`).
- Scan: `SELECT id, version, length(CAST(body AS BLOB)) FROM goals WHERE project_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3`
  over `goals_by_project (project_id, id)` (`src/state/read_indexes.sql:4`).
- Per-kind cap `COCKPIT_GOAL_BODY_BYTES`. Body decoded as `Goal`; body `id`,
  `project_id`, `version` equal the index or the body is `Withheld(Invalid)`.
- `accepted` = `EXISTS goal_authority` for the row (one primary-key probe).
- No Task count is computed.

### 5.6 `CockpitTasks`

Steps, in this order, all inside the read transaction:

1. **Scope.** `SELECT version, length(CAST(body AS BLOB)) FROM goals WHERE id=?1 AND project_id=?2`;
   missing → the existing untyped refusal. Cursor checks (§5.3 step 3).
2. **Inventory bound, before anything else is read:**
   `SELECT count(*) FROM (SELECT 1 FROM tasks WHERE goal_id=?1 AND project_id=?2 LIMIT ?3)`
   with `?3 = COCKPIT_GOAL_TASKS + 1`. A result above `COCKPIT_GOAL_TASKS` →
   `Unavailable{ReadProjectionTooLarge}`. The limit is inside the aggregate, so
   at most `COCKPIT_GOAL_TASKS + 1` index entries are visited. `tasks.goal_id`
   determines `project_id` through the foreign key to `goals(id, project_id)`
   (`src/state/schema.sql:14–25`), so the count equals the Goal's inventory.
3. **Goal header.** If the Goal body is within `COCKPIT_GOAL_BODY_BYTES` and
   decodes with matching identity: `accepted` (`EXISTS goal_authority`),
   `pipeline` (`is_pipeline_goal`, `src/state/execution/pipeline/status.rs:9–19`),
   `pipeline_held` = `EXISTS(SELECT 1 FROM pipeline_runs WHERE goal_id=?1 AND project_id=?2 AND state='held')`
   (index `pipeline_runs_by_goal_project`; at most one run per Task and one per
   Goal, `src/state/execution/pipeline.sql:49–51`, so at most
   `COCKPIT_GOAL_TASKS + 1` entries after step 2), and the Project row by primary
   key (cap `COCKPIT_PROJECT_BODY_BYTES`) for `limit_of`
   (`src/state/runtime/goals.rs:789–791`). Otherwise `Unreadable`.
4. **Ids.** `SELECT id FROM tasks WHERE goal_id=?1 AND project_id=?2 AND id>?3 ORDER BY id LIMIT ?4`
   (`?4 = maximum + 1`). `tasks_by_goal` is not ordered by id
   (`schema.sql:25`), so this sorts ids only, at most `COCKPIT_GOAL_TASKS`
   entries after step 2. No index is added.
5. **Rows.** For those ids only, by primary key: `version`, `issue`,
   `length(CAST(body AS BLOB))`; then §5.3 steps 5–7 with per-kind cap
   `COCKPIT_TASK_BODY_BYTES`. The decoded `Task` (`src/domain.rs:301–324`) MUST
   match `id`, `project_id`, `goal_id`, `version` and the `issue` column.
6. **Wait and effective state** per decoded row (§5.7).

Accepted and proposed Goals are both readable. Terminal Goals are readable; their
non-terminal Tasks keep their waits (the existing queue contract,
`read.rs:851–853`).

### 5.7 Wait derivation (`src/state/runtime/cockpit.rs`)

Waits are computed for the rows of this page, in this transaction. There is no
cross-page join, no queue cursor and no version matching between two readers.

**Goal header wait** (header `Readable` only):

| Source | Reason |
| --- | --- |
| Goal state `WaitingHuman` / `Paused` / `Blocked` (the existing `goal_state_fact`, `read.rs:1043–1050`) | `GoalWaitingHuman` / `GoalPaused` / `GoalBlocked` |
| `pipeline_held` | `PipelineHeld` |
| Step 2 count = 0 and Goal not terminal | `GoalWithoutTasks` |
| `limit_of(project).is_some()` (value never projected) | `ProjectLimitUnsupported` |
| Project row unreadable | `ProjectUnreadable` |

The existing queue's Goal-lane `Unavailable` reasons for native/pipeline
continuation (`goals.rs:746–766`) describe rrxd continuation availability, not
waits, and are not projected.

**Task row** (`header` `Unreadable` → `wait = Unknown[GoalUnreadable]`,
`effective = Unknown{GoalUnreadable}`):

| Case | `effective` | `wait` |
| --- | --- | --- |
| Pipeline Goal, run for this Task by `pipeline_run_per_task` (`pipeline.sql:49`) is `held` | `WaitingHuman` | `WaitingForHuman[PipelineHeld]` |
| … run `completed` / `abandoned` | `Completed` / `Cancelled` | `None` |
| … run `running` | `Unknown{PipelineStageNotProjected}` | `Unknown[PipelineStageNotProjected]` |
| Goal not accepted | stored state | `Unknown[GoalNotAccepted]` |
| Non-pipeline Goal, stored Task state terminal (`Completed`, `Cancelled`, `Failed`, `Merged`) | stored state | `None` (the existing queue also skips terminal Tasks, `read.rs:893`) |
| Otherwise (including a pipeline Goal with no run for this Task) | `effective_state(task, observe(..))` (`src/state/runtime/waiting.rs:20–29`, `:132–`) | reasons of `task_facts(tx, task, goal, epoch)` (`read.rs:1005–1041`) |

The pipeline mapping repeats the existing run-state mapping
(`src/state/execution/pipeline/status.rs:211–214`). Running pipeline stages are
not projected in this version; they show `unknown`, never a stored state that
the pipeline does not update (`src/state/execution/pipeline/tests/b9.rs:175–192`).

**Classification.** One function maps `AttentionFact` → `CockpitWaitReason` with
an exhaustive `match` and no wildcard arm, so a new `AttentionFact` variant does
not compile until classified. A second exhaustive function maps reason → class:

| Class | Reasons |
| --- | --- |
| `WaitingForHuman` | `GoalWaitingHuman`, `TaskWaitingHuman`, `TaskWaitingApproval`, `PipelineHeld` |
| `WaitingSystem` | `QuotaWait`, `CapacityWait`, `WorkflowWait`, `GoalPaused`, `GoalBlocked`, `GoalWithoutTasks`, `ProjectLimitUnsupported` |
| `Unknown` | `Unavailable{..}`, `StoredUnqualified`, `GoalUnreadable`, `ProjectUnreadable`, `GoalNotAccepted`, `PipelineStageNotProjected` |

Several reasons combine with precedence `WaitingForHuman` > `Unknown` >
`WaitingSystem` > `None`: a known human wait is never hidden, and an unknown fact
is never shadowed by a system wait. All reasons are listed (deduplicated, at most
`COCKPIT_WAIT_REASONS`). `None` requires zero reasons.

### 5.8 Data that never crosses the projection

Project `config_ref`, `rule_refs`, `environment_refs`, raw `blocked_reason`,
`max_tasks`; Goal objective, criteria, constraints, non-goals, source refs,
blockers; Task acceptance criteria, blockers, artifacts, revision,
`next_action`, executor, reviewers, workflow and risk class; every Session field;
`Record.data`, `AuditEvent.data`, Usage, `scheduler_tasks.attention` text;
attention operations and `expected_version`s; `WorkflowWait.detail`;
`next_due`. Values failing a bound are `Withheld` with no part of the value.

Projected `base_branch` and `repository` are data, not authority. A consumer
re-validates them before use (`git check-ref-format --branch` before passing a
branch to Git, §8.2).

### 5.9 Per-request work bounds

| Reader | Index rows examined | Bodies decoded | Decoded bytes |
| --- | --- | --- | --- |
| `CockpitProjects` | ≤ `maximum + 1` | ≤ `maximum` | ≤ `COCKPIT_PAGE_DECODE_BYTES` |
| `CockpitGoals` | ≤ `maximum + 1` (+1 Project probe, + one `goal_authority` probe per row) | ≤ `maximum` | ≤ `COCKPIT_PAGE_DECODE_BYTES` |
| `CockpitTasks` | ≤ `COCKPIT_GOAL_TASKS + 1` (step 2) + ≤ `COCKPIT_GOAL_TASKS` (step 4 sort) + ≤ `COCKPIT_GOAL_TASKS + 1` (held probe) + per-row probes | Goal + Project + ≤ `maximum` Tasks | ≤ `COCKPIT_GOAL_BODY_BYTES + COCKPIT_PROJECT_BODY_BYTES + COCKPIT_PAGE_DECODE_BYTES` |

Per-row probes in `task_facts` and `observe` are each `LIMIT 1` or `LIMIT 2` by
Task scope (`waiting.rs:35–60`, `:172–183`, `read.rs:1024–1036`). Because each
request is bounded, the synchronous Store work that can continue after a client
timeout is bounded by the same table. Residuals: §17.

---

## 6. Client sweep (`src/cockpit/projection.rs`)

### 6.1 One request

Each rrxd request opens its own connection, strictly one at a time, so the
cockpit holds at most one of rrxd's `MAX_CONNECTIONS` permits
(`src/cli/service.rs:27`, `:189–197`). The whole request (discovery, connect,
`Hello`, send, receive) runs under `COCKPIT_REQUEST_TIMEOUT`.

| Step | Source | Result label |
| --- | --- | --- |
| `endpoint::discover` → `Absent` (`src/cli/endpoint.rs:291–292`) | No descriptor | banner `rrxd_absent` |
| `discover` → `Invalid` (`endpoint.rs:293–294`: malformed, mismatched, refused, timed out or another protocol) | Not distinguished by the cockpit | banner `rrxd_unavailable` ("start or restart `rrx serve` with this binary") |
| `Hello` identity (instance, epoch) differs from the previous request | `discover` → `Valid(identity, ..)` | drop the whole cache, restart from the Projects scope next sweep |
| `request_id` | A fresh `Uuid::new_v4()` per request, as `src/cli/client.rs:9`; `Hello` carries none (`service.rs:204–207`) | — |
| Response `Rejected` (`src/runtime/control.rs:305`) | The cockpit uses the typed response, not `client::request`, which turns `Rejected` into an error (`client.rs:27–30`) | scope `refused` |
| `Unavailable{ReadScopeChanged}` / `{ReadCursorInvalid}` | §5.3 | scope restarts (§6.3) |
| `Unavailable{ReadProjectionTooLarge}` | §5.6 step 2 | scope `too_large` |
| Timeout or transport error | — | end the sweep; banner `rrxd_unreachable`; facts keep their `observed_at` |

A timed-out read may still complete inside rrxd; it is read-only and bounded
(§5.9), so nothing is lost or repeated.

### 6.2 Order and budget

A **scope** is the Projects list, one Project's Goals, or one Goal's Tasks.
Scopes form one rotation queue ordered by ids: the Projects scope, then for each
readable non-`Removed` Project its Goals scope, then for each Goal (terminal
included) its Tasks scope. A sweep starts no more often than
`COCKPIT_SWEEP_INTERVAL` and stops at `COCKPIT_SWEEP_REQUESTS` requests,
`COCKPIT_SWEEP_BYTES` response bytes or `COCKPIT_SWEEP_DEADLINE`. It saves one
continuation `(scope, cursor, partial rows)` and resumes there next sweep. When
the queue is exhausted, a new rotation begins with a queue rebuilt from the
published snapshot.

### 6.3 Publication, retries and retention

- A scope's rows are **published** only when its cursor chain reaches
  `next = None`. Until then the previous published read of that scope stays,
  with its own `observed_at` (the time of the scope's first page). Partial rows
  of at most one in-progress scope are held.
- `ReadScopeChanged` / `ReadCursorInvalid`: discard that scope's partial rows;
  the scope restarts from its first page at its next turn in the rotation. After
  `COCKPIT_SCOPE_RESTARTS_UNSTABLE` consecutive restarts it is labelled
  `unstable` (and keeps being retried at its turns).
- `ReadProjectionTooLarge` → `too_large`; `Rejected` → `refused`. Both are
  retried at the scope's next turn. There is no "wait for a parent version"
  rule, so a repaired or updated scope is re-read within one rotation.
- Publishing a Projects scope drops every Goals and Tasks scope of a Project
  that is absent, `Removed` or `Withheld`. Publishing a Goals scope drops the
  Tasks scopes of absent or `Withheld` Goals.
- Caps: at most `COCKPIT_CACHE_PROJECTS` Projects, `COCKPIT_CACHE_GOALS` Goals
  and `COCKPIT_CACHE_TASKS` Tasks are queued and held. Beyond a cap, the lowest
  ids are kept and the snapshot is marked `truncated`.

### 6.4 Display rules

- A Task row's wait and effective state are shown as observed only while
  `now - observed_at ≤ COCKPIT_WAIT_TTL`; older → `unknown (stale)`.
- "No wait" is shown only for `CockpitWaitClass::None` on a fresh row. A Task
  never read, or in an unpublished scope, is `unknown`.
- Goal-level waits come only from the latest published `CockpitTaskPage`
  header of that Goal.
- Human waits are counted from `WaitingForHuman` only; `WaitingSystem` is shown
  separately and never counted as human.

---

## 7. Terminal bindings (#122; Store schema 18)

### 7.1 Record

```text
TerminalBinding {
  id: BindingId (UUID, never reused), version (bumped on every change),
  project_id, goal: Option<GoalId>, issue: Option<u64>,
  target: TmuxPaneIdentity | GhosttyTerminalIdentity,   // §10.4, §12.2
  worktree: WorktreeKey,                                // §8.2
  confirmed_at, updated_at, state: Live | Cleared
}
table terminal_bindings: id PK, project_id FK projects(id), target_key TEXT
  (canonical JSON of target), version, state, body (json_valid)
unique index on (target_key) WHERE state = 'live'
```

A binding never grants input and is never read by admission, scheduling, the R4.1
occupancy union, stop or settlement.

### 7.2 Mutation path

1. The browser shows an unresolved terminal with a **candidate code** (8
   base32 characters, random, `CANDIDATE_CODE_TTL`, valid only in this cockpit
   process). The code names a candidate; it is not a credential.
2. `rrx cockpit bind <candidate> --project <selector> [--goal <id>] [--issue <n>]`
   talks to the cockpit over its private socket (0700 directory, 0600 socket,
   peer UID both ways; the `src/cli/endpoint.rs` pattern in the cockpit's own
   state directory).
3. The cockpit re-verifies the target (guarded identity query, §10.6), re-derives
   the WorktreeKey (§8.2), reads the Project and Goal through `CockpitProjects`
   / `CockpitGoals`, and reads the current binding through `TerminalBindingList`.
   The CLI prints identity, WorktreeKey, Project, Goal, Issue and the current
   binding (`absent` or `{id, version}`), and the digest of that confirmation
   text, then requires an interactive `y`.
4. **After `y`, immediately before commit**, the cockpit repeats step 3. If the
   confirmation digest differs, it refuses with `changed_while_confirming` and
   sends nothing.
5. `TerminalBindingSet { request_id, instance, epoch, project, expected_project_version,
   goal: Option<{id, expected_version}>, issue, target, worktree,
   expected: Absent | Record { id, version } }`.
6. rrxd refuses with the preimage unchanged unless: the Project is `Registered`
   at `expected_project_version`; the Goal belongs to it at its version;
   `worktree.common_dir` and `worktree.base_root_commits` equal the Project's
   stored identity; and `expected` matches exactly. `Absent` fails if any Live
   binding exists for the same `target_key`. `Record{id, version}` fails unless
   that exact row is Live at that version; a cleared-then-recreated binding has a
   new id, so a recycled version can never match.
7. `rrx cockpit unbind <binding-id> --expected <version>` → `TerminalBindingClear`
   (soft delete, version bump, CAS on id and version).

No HTTP route mutates bindings. Both writes are object-scoped writes in issue-81
R2.6 terms and pass `HumanIngress::check` (`src/runtime/control.rs:626–635`).
`TerminalBindingList { project: Option<ProjectId>, after, maximum }` follows the
§5.3 algorithm.

### 7.3 Display

A binding is `operator_confirmed` only while its target identity and WorktreeKey
re-verify. Otherwise it is `stale`, with the old and current values. It is never
re-pointed silently.

---

## 8. Association, attribution and state (#122)

### 8.1 Source labels

Each displayed field carries exactly one label: `runtime` (an rrxd record),
`operator_confirmed` (a verifying Live binding), `inferred` (a cockpit derivation;
the rule id is shown) or `unknown` / `unavailable` (no source, or a typed reason).

| Field | Allowed sources |
| --- | --- |
| Project / worktree grouping of a terminal | `inferred` (§8.2); `operator_confirmed` |
| Goal, Issue, Task of a specific terminal | `operator_confirmed` only. Inference may suggest a candidate Issue from the branch name, labelled `inferred`, never "linked" |
| Goal, Phase, Issue, branch of a worktree | `runtime` from Task rows whose `worktree` equals the WorktreeKey root (shown at worktree level) |
| Agent of a terminal | `inferred` from `pane_current_command` against a fixed list (`claude`, `codex`) |
| Model | `unavailable` (Q2) |
| Branch of a terminal | `inferred` from the worktree HEAD probe |
| Last activity / elapsed | `inferred` from `#{pane_activity}` / `#{session_created}` |
| PR | `unavailable` (Q3) |

### 8.2 Repository and worktree matching

```text
WorktreeKey = { common_dir, git_dir, worktree_root (canonical), root_dev, root_ino,
                base_root_commits (sorted) }
```

- Probe from a pane cwd: `git -C <cwd> rev-parse --path-format=absolute --show-toplevel --git-common-dir --git-dir`,
  then for each candidate Project whose projected `base_branch` passes
  `git check-ref-format --branch`: `git rev-list --max-parents=0 refs/heads/<base_branch>`.
  Fixed Git path, cleared environment (`PATH=/usr/bin:/bin`, `HOME` = cockpit
  state dir, `GIT_OPTIONAL_LOCKS=0`, `GIT_TERMINAL_PROMPT=0`,
  `GIT_CONFIG_NOSYSTEM=1`, `GIT_NO_LAZY_FETCH=1`, `GIT_ALLOW_PROTOCOL=`), argv
  only, `COCKPIT_GIT_TIMEOUT`, at most `COCKPIT_GIT_PROBES_PER_POLL` per poll.
  Failure or timeout → `unknown`.
- A candidate match needs `common_dir` equal and the root-commit set equal to a
  Registered Project's projected `repository`. Zero → `unregistered`; more than
  one → `ambiguous` (kept visible, RC1). A path match alone is never a match.
- Every refresh re-derives the key. A change of `git_dir`/`root_ino` → `moved`;
  of `common_dir`/root commits → `mismatch`. Both make bindings `stale`.

### 8.3 Terminal states

| State | Rule |
| --- | --- |
| `waiting_for_human` (`runtime`) | Only on Goals, Tasks and worktrees (§5.7); on a terminal only through a binding |
| `waiting_system` (`runtime`) | §5.7 system class; never counted as human |
| `waiting_for_human` (`inferred`) | Terminal-text rule match on the visible screen (§8.4). Always labelled `inferred` with rule id and `observed_at`; never merged with a runtime wait |
| `active` / `stopped` / `failed` (`inferred`) | `pane_dead` + `pane_dead_status` (stopped / failed); activity within `COCKPIT_ACTIVE_WINDOW` (active) |
| `unknown` | No observation, observation older than `COCKPIT_OBSERVATION_TTL`, timeout, not admitted or ineligible server |

### 8.4 Observation without an open view

Every `COCKPIT_OBSERVE_INTERVAL`, per admitted server: one guarded
`list-panes -a -F <fixed format>` (no content). For at most `COCKPIT_TAIL_PANES`
panes whose inferred agent is in the fixed list: one guarded visible-screen
capture (no history, no `-e`, §10.7), of which only the last
`COCKPIT_TAIL_LINES` non-empty lines are matched. The bytes are matched against fixed rules in memory and dropped. Only
`{rule_id, observed_at}` is kept. Each observation replaces the previous one; a
pane with no match in its latest observation has no inferred wait. History
before the visible screen is never matched.

---

## 9. Browser HTTP and WebSocket (#121)

### 9.1 Listener and origin

- Bind exactly `127.0.0.1` with an ephemeral or configured port. Re-read the
  bound address and refuse unless it is `127.0.0.1`. No IPv6, no `0.0.0.0`.
- One canonical origin `http://127.0.0.1:<port>`. `Host` MUST equal
  `127.0.0.1:<port>` exactly; anything else, including `localhost:<port>`, gets
  `421` with one fixed static body that contains no data. The CLI always opens
  the canonical URL.
- Every response: `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`,
  `Cross-Origin-Resource-Policy: same-origin`, a strict CSP
  (`default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'`),
  no CORS header, no `Set-Cookie`. Assets are embedded in the binary.

### 9.2 Request rules

| Request | Rule |
| --- | --- |
| `GET /`, `GET /assets/*` | Host check only; returns no data |
| Every `/api/*` | POST only (others 405). `Origin` present and equal to the canonical origin. `Content-Type: application/json`. `X-Rrx-Build: <build-id>` present. `Sec-Fetch-Site`, if present, `same-origin`. Bodies `deny_unknown_fields` and ≤ `COCKPIT_API_BODY_BYTES` |
| WS `/ws/pane` | `Origin` equal to the canonical origin; subprotocol `rrx-cockpit.<build-id>`; first message `{type:"auth", token}` within `WS_AUTH_TIMEOUT` |

### 9.3 Sessions

`rrx cockpit open [--allow-input]` mints a one-time launch code (256-bit,
`LAUNCH_CODE_TTL`, single use) in the URL fragment. The page clears the fragment
and calls `POST /api/session` to get a view token (256-bit, `sessionStorage`,
bearer). Tokens are kept as SHA-256 digests in memory only, with
`SESSION_ABSOLUTE` / `SESSION_IDLE` expiry. A cockpit restart invalidates all.
The response includes a 6-character session label shown in the header.
`rrx cockpit sessions` lists labels, creation time and input eligibility;
`rrx cockpit revoke (--session <label> | --all)` revokes.

### 9.4 Endpoints (closed list)

| Method | Path | Auth | Purpose |
| --- | --- | --- | --- |
| GET | `/`, `/assets/*` | none | Static app |
| POST | `/api/session` | launch code | Code → view token |
| POST | `/api/session/end` | view | Logout |
| POST | `/api/overview` | view | Snapshot page `{cursor?}` from the cockpit's in-memory snapshot (never a direct rrxd call) |
| POST | `/api/ghostty/discover` | view | Run the fixed list script |
| POST | `/api/ghostty/focus` | view | `{target_token}` |
| WS | `/ws/pane` | first-message token | One pane: snapshot frames; grant, input, revoke messages |

### 9.5 Grants, commit point and revocation

All browser authority state lives in one `Authority` value behind one mutex:
sessions (label, digest, generation, revoked), connections (`connection_id`,
session, target identity, current grant, in-flight delivery, used delivery ids),
grants, and the delivery ring. The mutex is held only for in-memory checks and
state transitions; it is never held across `.await`, subprocess spawn or I/O.

- A WS connection is bound to one `target_token` at open and gets a random
  `connection_id`.
- `{type:"grant_request", target_token}` is accepted only if the session is
  input-eligible, the message follows a click in the confirmation dialog showing
  the exact identity, and the connection's latest snapshot frame matches the
  identity and is no older than `COCKPIT_INPUT_FRAME_MAX_AGE`. A grant is
  `{grant_id (random), session, connection_id, identity, created_at, expires_at}`
  with `GRANT_IDLE` / `GRANT_ABSOLUTE`. A new grant on the same connection
  replaces the old one; the old `grant_id` is dead.
- Input message: `{type:"input", grant_id, delivery_id, seen_frame_id, bytes}`.

```text
lock Authority
  session live ∧ not expired (monotonic); connection open ∧ connection.session == session
  grant = connection.grant; grant.id == msg.grant_id; grant live ∧ not expired
  frame(seen_frame_id) on this connection; frame.identity == grant.identity; age ≤ max
  no in-flight delivery on this connection (else `busy`, not queued)
  delivery_id unused on this connection (else `replayed`)
  ── commit point: record {delivery_id, grant_id, state: dispatched}; connection.in_flight = delivery_id
unlock
spawn guarded send-keys (§10.6)  ── outside the lock
lock Authority
  record outcome: accepted_by_tmux | refused (target_stale) | unknown
  refused or unknown → grant dead; in_flight = none
unlock; reply {delivery_id, outcome}
```

- Every invalidation (`{type:"revoke"}`, session revoke, `revoke --all`,
  logout, connection close, expiry, identity change, grant replacement) runs
  under the same lock. A delivery is therefore ordered either before the
  invalidation (it is already `dispatched` and is reported to its WS with its
  outcome) or after it (refused, nothing spawned). One lock orders all targets,
  so a global revoke is ordered against input to any target.
- `accepted_by_tmux` means the guarded command reported its nonce line; it is an
  observation that tmux ran `send-keys`, not a receipt by the application.
- `unknown` is final: the grant dies, nothing is retried, and the operator must
  view a fresh frame and grant again.
- The browser keeps typed bytes in tab memory while a delivery is in flight and
  sends them as one frame after the reply. On `revoked`, `target_stale`,
  `unknown`, `grant_replaced` or close it drops them and shows how many bytes
  were dropped.
- Frame limit `COCKPIT_INPUT_FRAME_BYTES`; rate `COCKPIT_INPUT_FRAMES_PER_SECOND`
  per grant. Only `isTrusted` keyboard, paste and IME `compositionend` events are
  forwarded. Paste containing a newline needs an extra confirmation (bracketed
  paste is not reproduced, §17).
- If P-T7 fails, input is restricted to printable ASCII plus C0 controls and
  other bytes are refused with `input_bytes_unsupported`.

---

## 10. tmux (#120)

### 10.1 Process rules

- Every invocation is `"<fixed tmux path>" -N -S <canonical socket> <template>`,
  spawned with `rrx-spawn-hygiene`, argv only, stdin `/dev/null`, cleared
  environment (`PATH=/usr/bin:/bin`, `LANG=en_US.UTF-8`; `TMUX`, `TMUX_PANE`,
  `TMUX_TMPDIR` never inherited), killed at `TMUX_COMMAND_TIMEOUT`.
- The builder is an enum of the templates in §10.7. Unrepresentable:
  `attach-session`, `-C`, `new-*`, `kill-*`, `respawn-*`, `split-window`,
  `pipe-pane`, `run-shell`, `set-option`, `set-hook`, `source-file`, `bind-key`,
  `switch-client`, `resize-*`, `refresh-client`, `load-buffer`, `set-buffer`,
  `paste-buffer`, `send-keys -K/-X/-R/-M`.
- The cockpit never signals a tmux server or pane process.

### 10.2 Discovery and admission

- **Filesystem-only listing** (no tmux I/O): the directory `tmux-<uid>` under
  the realpath of `/tmp` (owned by the UID, mode 0700, not a symlink). An entry
  is taken only if `lstat` shows a socket owned by the UID with link count 1.
  Such a socket is listed by name with state `not_admitted`. Custom
  `TMUX_TMPDIR` and other directories are not supported.
- **Admission** is a precondition for any command to that server. A server is
  admissible only if (a) the fixed tmux client's own version (`tmux -V`, no
  server contact) is in `TMUX_PROVEN_VERSIONS`, and (b) B1 has passed for that
  version, which shows that the first-contact argv and the guarded templates run
  no user hook or alias code. Until both hold, no tmux command is sent to any
  discovered socket.
- **First contact** (`display-message -p <GENFMT>`, §10.7) reads `socket_path`,
  `pid`, `start_time`, `version`. The server MUST report exactly the canonical
  discovered path (P-T4) and a `version` in `TMUX_PROVEN_VERSIONS`; otherwise
  `excluded_foreign` or `unsupported_version` and nothing more is sent. This
  excludes unit-private sockets of rrx execution roots
  (`src/execution/resources.rs:280`, `src/execution/tools.rs:240–249`).
- **Hook eligibility** once per generation: `show-hooks -g` and
  `show-hooks -t <session>`. Any of `after-if-shell`, `after-send-keys`,
  `after-display-message`, `after-capture-pane`, `after-list-panes`,
  `after-show-hooks`, `command-error` set → `ineligible_hooks` (listed by socket
  name; not observed, no input). Repeated each poll (P-T3 decides completeness).

### 10.3 Version pin

`TMUX_PROVEN_VERSIONS` starts empty. Every guard includes
`#{==:#{version},<V>}`. A version is added only by the rule in §18.3 B4.

### 10.4 Identity

```text
TmuxServerGeneration = { socket_path (canonical), server_pid, server_start_time, version }
TmuxPaneIdentity     = { generation, session_id, window_id, pane_id, pane_pid }
```

The browser sees only an opaque **target token**: HMAC-SHA256 with a per-process
random key over the canonical identity. A token from another process,
generation or pane does not resolve.

### 10.5 Output frames, sanitising and retention

- A pane view polls one guarded snapshot every `COCKPIT_VIEW_INTERVAL`
  (`COCKPIT_VIEW_HIDDEN_INTERVAL` when hidden), at most `COCKPIT_MAX_VIEWS`
  views per cockpit. Each frame is a whole-screen replacement
  `{frame_id, identity, width, height, cursor, alternate_on, cells}`; there is
  no incremental stream.
- If the guard refuses or the identity differs, the frame is not sent. The view
  clears, shows `target_stale`, and any grant on that connection dies.
- Sanitising: only printable text, `\n` and CSI SGR (`ESC [ <digits;> m`) pass.
  Every other escape (OSC 8, OSC 52, titles, DA/DSR/CPR, mouse and paste mode
  switches) and every C0 except `\n` are removed. No link detection; nothing is
  clickable.

| Place | Retention |
| --- | --- |
| Disk | Never: no log, cache, rrxd record or crash dump of screen content |
| Cockpit memory | Latest frame per open view; transient tail bytes until the rule match |
| rrxd | Never receives screen content |
| Browser | xterm.js memory only; nothing in `localStorage`/IndexedDB; cleared on stale, revoke, logout and `pagehide` (best effort; Chrome's own memory and swap are not guaranteed) |
| Delivery ring | `DELIVERY_RING` entries `{time, session label, grant_id, delivery_id, byte count, outcome}`; never bytes or screen text |

### 10.6 Guarded operation

```text
tmux -N -S <sock> if-shell -F -t <pane_id> '<COND>' '<TRUE>' 'display-message -p "rrx <nonce> refused"'

COND (nested binary #{&&:…}) =
  #{==:#{version},<V>} ∧ #{==:#{socket_path},<path>} ∧ #{==:#{pid},<server_pid>} ∧
  #{==:#{start_time},<t>} ∧ #{==:#{session_id},<s>} ∧ #{==:#{window_id},<w>} ∧
  #{==:#{pane_id},<p>} ∧ #{==:#{pane_pid},<q>} ∧ #{==:#{pane_dead},0}
  [input only:] ∧ #{==:#{synchronize-panes},0} ∧ #{==:#{pane_synchronized},0} ∧
                 #{==:#{pane_in_mode},0} ∧ #{==:#{pane_input_off},0}
```

- `<nonce>` is 128-bit hex per call. `TRUE` begins with
  `display-message -p "rrx <nonce> ok"`. A result counts only if the first stdout
  line equals that line and the exit status is 0.
- Substituted values come only from the cockpit's parsed observations and MUST
  match `%[0-9]+`, `@[0-9]+`, `\$[0-9]+` (COND only), decimal, lowercase hex, or
  canonical path `[A-Za-z0-9_./-]+`; anything else refuses before argv is built.
  No `$`, quote, `;` or `#` from data appears in a string tmux parses as a
  command.
- Claim under proof (B2, P-T5): COND and TRUE run without interleaving of another
  client's command or pane exit/respawn. **If not proven, input is disabled.**
  There is no fallback to a separate check followed by `send-keys`.

### 10.7 Templates (the complete set)

| Template | Guard | Purpose |
| --- | --- | --- |
| `display-message -p <GENFMT>` | none (first contact, after admission) | generation |
| `show-hooks -g`; `show-hooks -t <session_id>` | generation | hook eligibility |
| `list-panes -a -F <PANEFMT>` | generation | discovery |
| `if-shell -F -t <pane> COND 'display-message …'` | pane identity | identity query |
| `if-shell -F … 'display-message …; display-message -p <SIZEFMT>; capture-pane -p -e -t <pane>'` | pane identity | snapshot |
| `if-shell -F … 'display-message …; capture-pane -p -t <pane>'` | pane identity | visible screen for inference (no `-S`/`-E`, so no history; no `-e`); only the last `COCKPIT_TAIL_LINES` non-empty lines are matched |
| `if-shell -F … 'display-message …; send-keys -H -t <pane> <hex…>'` | pane identity + input terms | input |

`GENFMT`, `PANEFMT` and `SIZEFMT` are compile-time constants in
`src/cockpit/tmux/template.rs`.

---

## 11. Versions, compatibility and recovery

| Surface | Contract |
| --- | --- |
| rrxd protocol (#119) | `PROTOCOL_VERSION` 14 → 15; `REPLACEABLE_PROTOCOLS` gains 15 (`src/cli/transport.rs:9–12`). Live discovery is exact-match (`endpoint.rs:30–37`): a 15 cockpit/CLI against a live 14 rrxd gets `Discovery::Invalid` (cockpit banner `rrxd_unavailable`), and vice versa. A second publisher is refused by the exclusive `endpoint.lock` |
| rrxd protocol (#122) | 15 → 16 for `TerminalBindingList/Set/Clear`, same rules. If another Issue takes a protocol number first, each step takes the next free number |
| Upgrade | 1. Old binary: `rrx daemon stop`. 2. Require `RuntimeStopped`; on `RuntimeStopPending` do not replace. 3. `rrx daemon status` not running. 4. Replace. 5. Start with the new binary. A leftover old descriptor from a crash is replaced because its protocol is replaceable |
| Store schema (#122) | `SCHEMA_VERSION` 17 → 18 adds `terminal_bindings` and its partial unique index, additive, one transaction, following the existing migration and writer-guard registration (`register_writer_contract`, `src/state/mod.rs:195`). A 17 binary refuses an 18 Store (`state/mod.rs:197–201`). Recovery: run the new binary or restore a pre-upgrade copy. No downgrade migration. #119–#121 change no schema |
| Cockpit CLI socket | Descriptor `{protocol: "cockpit-local.1", build_id}` in the cockpit state dir. The CLI refuses a different `build_id` with "restart `rrx cockpit serve`" |
| Browser assets | `X-Rrx-Build` and the WS subprotocol carry `build_id`; mismatch → `409 reload_required` |

## 12. Regular Ghostty terminals (#120)

### 12.1 Closed capability

Exactly two operations, `List` and `Focus(id)`, each one compile-time embedded
script run as `/usr/bin/osascript <script-file> <argv…>`:

- `list.applescript`: `if application id "com.mitchellh.ghostty" is running then`
  → `{id, title, working directory}` per terminal; else `not_running`.
- `focus.applescript <id>`: the same running check, then in the same script
  count terminals whose id equals `argv[1]`. Exactly one → that terminal's
  dedicated focus verb. Zero → `stale`. More → `ambiguous`.
- Scripts never use a generic verb (`perform action`), `input text`,
  `keystroke`, `do script`, `write`, `System Events` or Accessibility.
- `id` from `list` MUST match `[A-Za-z0-9-]{1,64}` before it is passed as argv.
  Titles and working directories are display data (`inferred`).

### 12.2 Identity, version and consent

- `GhosttyTerminalIdentity = { app_version, terminal_id }`.
- `app_version` is read from the bundle's `Info.plist` (file read, no Apple
  Event) and MUST be in `GHOSTTY_PROVEN_VERSIONS` (starts empty); otherwise
  `unsupported_version`.
- The first Apple Event is sent only after the operator presses "Discover
  Ghostty terminals". Denied or not-determined consent → typed message pointing
  to System Settings → Privacy & Security → Automation. No `tccutil`, no retry
  loop, no UI-scripting fallback. Focus needs a view session and is limited to
  one per `GHOSTTY_FOCUS_MIN_INTERVAL`.

## 13. Closed command surfaces and CLI

`rrx cockpit serve | open [--allow-input] | sessions | revoke (--session <label> | --all) | bind <candidate> --project … [--goal …] [--issue …] | unbind <id> --expected <v>`.

No CLI command creates a grant.

## 14. Dependencies

| Dependency | Use | Rule |
| --- | --- | --- |
| `hyper` (HTTP/1 server only) | Listener | Added in #121; `Cargo.lock` diff reviewed; no TLS, no HTTP/2 |
| `tokio-tungstenite` (existing, `handshake`) | WS upgrade | Unchanged version |
| xterm.js (vendored, no addons) | Pane view | Embedded file with its SHA-256 recorded in the PR |

## 15. Constants (each defined once; tests reference the names)

| Name | Start value | Defined in |
| --- | --- | --- |
| `COCKPIT_PAGE_MAXIMUM` | 32 | `src/runtime/control/cockpit.rs` |
| `READ_PAGE_BYTES` (reused) | 256 KiB | `src/state/runtime/read.rs:22` |
| `GOAL_TITLE_BYTES` (reused) | 512 | existing |
| `COCKPIT_PAGE_DECODE_BYTES` | 4 MiB | `src/state/runtime/cockpit.rs` |
| `COCKPIT_PROJECT_BODY_BYTES` | 64 KiB | same |
| `COCKPIT_GOAL_BODY_BYTES` | 4 MiB | same |
| `COCKPIT_TASK_BODY_BYTES` | 1 MiB | same |
| `COCKPIT_GOAL_TASKS` | 4096 | same; the literal in `scoped_tasks` (`goals.rs:321`) is replaced by this name with no behaviour change |
| `COCKPIT_PATH_BYTES` / `COCKPIT_NAME_BYTES` / `COCKPIT_BRANCH_BYTES` / `COCKPIT_PHASE_BYTES` | 4096 / 256 / 255 / 128 | same |
| `COCKPIT_ROOT_COMMITS` / `COCKPIT_WAIT_REASONS` | 16 / 16 | same |
| `COCKPIT_REQUEST_TIMEOUT` / `COCKPIT_SWEEP_INTERVAL` / `COCKPIT_SWEEP_DEADLINE` | 2 s / 5 s / 3 s | `src/cockpit/limits.rs` |
| `COCKPIT_SWEEP_REQUESTS` / `COCKPIT_SWEEP_BYTES` | 24 / 4 MiB | same |
| `COCKPIT_WAIT_TTL` / `COCKPIT_SCOPE_RESTARTS_UNSTABLE` | 60 s / 3 | same |
| `COCKPIT_CACHE_PROJECTS` / `_GOALS` / `_TASKS` | 1024 / 4096 / 16384 | same |
| `TMUX_COMMAND_TIMEOUT` / `COCKPIT_OBSERVE_INTERVAL` / `COCKPIT_OBSERVATION_TTL` / `COCKPIT_ACTIVE_WINDOW` | 2 s / 5 s / 15 s / 60 s | same |
| `COCKPIT_TAIL_PANES` / `COCKPIT_TAIL_LINES` | 16 / 15 | same |
| `COCKPIT_VIEW_INTERVAL` / `COCKPIT_VIEW_HIDDEN_INTERVAL` / `COCKPIT_MAX_VIEWS` | 300 ms / 2 s / 4 | same |
| `COCKPIT_INPUT_FRAME_MAX_AGE` / `COCKPIT_INPUT_FRAME_BYTES` / `COCKPIT_INPUT_FRAMES_PER_SECOND` | 3 s / 1024 / 32 | same |
| `COCKPIT_GIT_TIMEOUT` / `COCKPIT_GIT_PROBES_PER_POLL` | 2 s / 8 | same |
| `LAUNCH_CODE_TTL` / `SESSION_ABSOLUTE` / `SESSION_IDLE` / `WS_AUTH_TIMEOUT` | 60 s / 12 h / 30 min / 5 s | same |
| `GRANT_IDLE` / `GRANT_ABSOLUTE` / `CANDIDATE_CODE_TTL` / `GHOSTTY_FOCUS_MIN_INTERVAL` | 30 min / 2 h / 10 min / 1 s | same |
| `COCKPIT_API_BODY_BYTES` / `DELIVERY_RING` | 16 KiB / 1024 | same |
| `TMUX_PROVEN_VERSIONS` / `GHOSTTY_PROVEN_VERSIONS` | empty | same |

Values change only after P-T10 has been recorded (Q6).

---

## 16. Impact analysis

### 16.1 Changed or added

| Target | Change | Kind | Unit |
| --- | --- | --- | --- |
| `src/runtime/control.rs` `ControlAction`, `ControlResponse`, `UnavailableReason`, `handle_read` (`:755–827`) | 3 read actions/responses, `ReadScopeChanged`, explicit arms | Wire, additive under protocol 15 | #119 |
| `src/runtime/control/cockpit.rs` | New DTOs, `Shown`, `Withheld`, wait types, `COCKPIT_PAGE_MAXIMUM` | Additive | #119 |
| `src/state/runtime/cockpit.rs`, `src/state/runtime/mod.rs` | Three Store readers, wait derivation, constants | Additive | #119 |
| `src/state/runtime/read.rs` `task_facts` (`:1005`) | Visibility `fn` → `pub(super)`; behaviour unchanged | Refactor | #119 |
| `src/state/runtime/goals.rs:321` | Literal 4096 → `COCKPIT_GOAL_TASKS` | Refactor, no behaviour change | #119 |
| `src/cli/transport.rs:9–12` | Protocol 15 (then 16) | Breaking for mixed versions, as every step | #119, #122 |
| `src/cockpit/` (new) | Sweep, tmux, Ghostty, Git probe, server, authority, assets | New code | #118–#122 |
| `src/cli/` | `rrx cockpit …` subcommands | Additive CLI | #121, #122 |
| `src/state/` schema, migration, writer guard | Schema 18, `terminal_bindings` | DB schema | #122 |
| `src/runtime/control.rs` | `TerminalBindingList/Set/Clear` | Wire, protocol 16 | #122 |
| `Cargo.toml`, `Cargo.lock` | `hyper` | Supply chain | #121 |
| `scripts/test-outside.sh` (new) | Outside test entry | Test infrastructure | first of #118/#119 |
| `doc/design/master/architecture.md` | Cockpit process, read surface, bindings | Master design | each implementing unit |

### 16.2 Affected places and plan

| Place (grep) | Effect | Plan |
| --- | --- | --- |
| Consumers of `UnavailableReason` variants in `src/cli/` (one named use, `src/cli/project.rs:160`; rendering is serde-based) | New variant | No edit; older CLIs never receive it (discovery refuses) |
| `ControlAction` matches: `handle_read` `_ => return Ok(None)` (`control.rs:819`) | New actions must not fall through | Explicit arms; T-A-ROUTE asserts each new action answers from `handle_read` |
| `HumanIngress::check` (`control.rs:626–635`) | Applies to all requests | Unchanged; new actions pass it |
| Endpoint/transport tests iterating `PROTOCOL_VERSION` / `REPLACEABLE_PROTOCOLS` | Constant change | Re-run unchanged |
| `scoped_tasks` callers (`GoalTasks`, `AttentionQueue`, `GoalFacts`) | Constant extraction | Re-run their tests unchanged |
| `ProjectList`, `ProjectStatus`, `ProjectGoals`, `GoalTasks`, `TaskSessions`, `AttentionQueue`, `TaskFacts`, `SessionView`, `PipelineGoalStatus` | Not called by the cockpit | Unchanged; T-A-COMPAT |
| R4.1 occupancy, admission, PhaseSupervisor, stop/shutdown | Must ignore bindings | Unchanged; T-RRXD |
| `src/execution/tools.rs`, `src/execution/resources.rs` (unit tmux sockets), `src/execution/ipc.rs` tool list | Unrelated sockets | Unchanged; excluded by directory scope and `socket_path` proof |
| issue-81 "No public listener" AC | rrxd only | Kept; T-BIND-NET |
| Environment `TMUX`, `TMUX_PANE`, `TMUX_TMPDIR`, `PATH`, `HOME`, `GIT_*` | Inherited by children | Never inherited by tmux/Git/osascript children (T-TMUX-ENV, T-GIT-ENV) |
| Constants and thresholds (§15) | Test fixtures sized from them | Fixtures are built from the constant names, never copied numbers |
| Socket path length | macOS `sun_path` 104 bytes | Outside tests put sockets under a short `mktemp -d` directory and assert length < 104 |

### 16.3 Not affected

Native adapters, Workflow/Review/Approval engines, pipeline actions, Goal
acceptance and the Store writers other than bindings: the cockpit reaches them
only through the pure readers.

## 17. Residual limits

- Same-UID processes can already type into any tmux pane and read any socket.
  The design protects against wrong-target delivery from races and against
  browser-origin attackers, not against same-UID malware.
- Hooks and aliases can change between the eligibility check and a guarded
  command; B1 measures this but cannot exclude every configuration.
- A server whose version differs from the qualified client version receives one
  first-contact command before it is excluded as `unsupported_version`; B1 is
  measured only for qualified versions.
- PID reuse with an equal `start_time`, or `pane_pid` reuse inside the same pane
  id, is not excluded beyond the combined COND terms.
- `length(CAST(body AS BLOB))` is evaluated for at most `maximum + 1` rows per
  request; whether SQLite reads overflow pages for it is not claimed. The
  per-Task Workflow record probe in `task_facts` (`waiting.rs:182–200`) is
  bounded to two rows per Task but not in bytes, as in the existing queue.
- A sweep is not a snapshot across scopes; a row created behind a cursor appears
  one rotation later.
- Running pipeline stages show `unknown`. Model and PR show `unavailable`.
- Bracketed paste is not reproduced.
- Browser memory and swap clearing is best effort.

---

## 18. Verification

### 18.1 In-process tests

Each property test has a negative control and a named mutation that MUST make it
fail. Results go to the PR as a table. Fixtures are sized from §15 names.

| ID | Property | Negative control / mutation |
| --- | --- | --- |
| T-A-PURE | 100 calls of each cockpit reader, on success and on every refusal, leave a fingerprint of every table in `sqlite_schema`, `total_changes()`, the audit count and the owner epoch unchanged | Control: `ProjectList` on a deleted-root Project changes the fingerprint. Mutation: call `reconcile_one` from `CockpitProjects` |
| T-A-NORECONCILE | A deleted-root Project reads as stored `Registered` with its stored identity | Mutation: recompute `repository_identity` |
| T-A-PAGE | Projects (incl. runs of `Removed`), Goals and Tasks, `maximum` ∈ {1, 7, `COCKPIT_PAGE_MAXIMUM`}, with page byte cuts forced by near-limit rows and decode-budget cuts: every eligible id exactly once, ascending, termination; a zero-row page with `next` advances past its `Removed` rows | Mutations: cursor = last scanned row (skips rows at a cut); `>` → `>=`; consume the lookahead |
| T-A-WORK | With a SQLite progress counter on the Store connection (rusqlite `hooks` feature, workspace `Cargo.toml:17`): the work of one page does not grow when 20,000 rows are added to other Projects/Goals, and a Goal with `2 × COCKPIT_GOAL_TASKS` Tasks is refused with `ReadProjectionTooLarge` at no more work than a Goal with `COCKPIT_GOAL_TASKS + 1`. A decode counter shows bodies and bytes within §5.9 | Mutations: move the inventory `LIMIT` outside the aggregate; add `NOT INDEXED` to a seek; select the body in the scan |
| T-A-SCOPE | Stale epoch or Goal version → `ReadScopeChanged`; unknown or foreign cursor row → `ReadCursorInvalid`; each writes nothing | Mutation: drop the version check |
| T-A-BOUND | A row with every field at its limit fits a page alone; over-cap body → that row `Withheld(TooLarge)` and paging continues; one bad field withheld alone; identity JSON invalid, unsorted, too long or non-hex → `repository` withheld; body/index mismatch → `Withheld(Invalid)` | Mutations: remove a field cap; remove the per-kind cap |
| T-A-TYPES | A Task body with `"version": true`, a body with a duplicate `id` key, and an oversized `Removed` Project: the first two → `Withheld(Invalid)`; the Project is returned as `Withheld` and its Goals are never requested by the sweep | Mutation: read identity fields with `json_extract` + `typeof` |
| T-A-WAIT | Human class is exactly the four reasons; every system reason maps to `WaitingSystem`; precedence holds for each pair; a quota-wait row change without a Task version change is visible on the next read; Tasks of an unpublished scope or older than `COCKPIT_WAIT_TTL` show `unknown` | Mutation: show `None` for an unread Task; swap precedence of `Unknown` and `WaitingSystem` |
| T-A-PIPE | Pipeline `held` (the `b9.rs` fixture) → Task `WaitingForHuman[PipelineHeld]` and header `PipelineHeld`; stored state is never shown as effective for a running pipeline Task; an unresolved Task under a cancelled Goal is read and shows its wait | Mutation: skip Tasks of terminal Goals; use the stored state for pipeline Tasks |
| T-A-PRIVATE | Markers in every §5.8 item, and a Project with `max_tasks` set to a unique marker number, never appear in any response of a full sweep or any browser message; the JSON key paths of fully populated rows ⊆ an approved allowlist (widening fails, narrowing does not) | Mutations: serialise the raw `Project`; include `AttentionFact::ProjectLimitUnsupported { stored }` |
| T-A-ROUTE | Each new action is answered by `handle_read`, not by the `_` fallthrough | Mutation: remove one arm |
| T-A-COMPAT | Existing tests of the readers in §5.1, `Events` and the CLI read commands pass with no edits to those test files (`git diff --stat` empty for them) | — |
| T-A-PROTO | `PROTOCOL_VERSION` is the new value; `REPLACEABLE_PROTOCOLS` contains every lower one; a live old descriptor is refused by `discover` without changing its bytes; a leftover old descriptor is replaced; a second publisher is refused | — |
| T-A-SCHEMA | #119–#121: `SCHEMA_VERSION` unchanged, no migration in the diff | — |
| T-SWEEP | Fake transport: at most one open request at any time; budgets stop a sweep and the continuation resumes; every scope is read within one rotation; a repaired scope is re-read at its next turn; partial rows never published; publishing a Projects/Goals scope drops children of absent parents; identity change drops the cache; each §6.1 row yields its label | Mutations: publish partial rows; issue the next request before the reply; keep children of a removed parent; retry only on parent version change |
| T-HOST | Only `Host: 127.0.0.1:<port>`; `localhost:<port>`, missing, `127.0.0.1.evil`, other port, IPv6 → 421 with the fixed body | Mutation: accept `localhost` |
| T-ORIGIN | `/api/*` needs POST, exact Origin, JSON, `X-Rrx-Build`; missing/`null`/other origin, GET, form type, `Sec-Fetch-Site: cross-site` refused; WS wrong Origin or subprotocol refused | Mutation: skip the Origin check |
| T-AUTH | Launch codes single-use and expiring; token from a previous process refused; WS without auth in time closed; token in the query ignored | — |
| T-NOCRED | No `Set-Cookie`, no CORS header on any response | — |
| T-SEP | View-only session: `grant_request` and input refused; eligible session without grant: input refused; no HTTP route reaches a binding write | — |
| T-NOAUTO | Discovery, view, reconnect, bind and unbind never create a grant | — |
| T-COMMIT | Revoke before commit → refused, spawner count 0; revoke after commit → reported `dispatched` with outcome; expiry at the boundary uses the monotonic clock; reused `delivery_id` refused; second frame in flight → `busy` | Mutation: move the commit record after the spawn |
| T-GRANT-RACE | Same connection: grant A, input frames with A, regrant B: every A frame after B is refused, B frames deliver. Two connections on different targets: `revoke --all` concurrent with input on both: every delivery is either refused with zero spawns or reported `dispatched` before the revoke; none after. 10,000 randomized interleavings with a fake spawner | Mutations: check `grant_id` outside the lock; per-target locks instead of one lock; omit `grant_id` from the input message |
| T-UNKNOWN | Killing the tmux child after spawn → `unknown`, grant dead, spawner count stays 1 | — |
| T-STALE | Token for another pane, generation or key does not resolve; a frame from a changed identity is never sent | — |
| T-TMUX-CMDSET | The template enum emits only §10.7; full argv equality per template (not names only); every argv starts with `-N -S`; `if-shell` always has `-F` and the full conjunction | Mutations: drop `-F`; drop one conjunct; add an argument |
| T-TMUX-GUARD | Every input argv contains all identity and input terms; data with `$`, `;`, `#`, quotes or spaces is refused before argv | Mutation: remove any one term |
| T-TMUX-ENV / T-GIT-ENV | Child environments contain only the fixed variables | — |
| T-SOCK | Symlinked dir, wrong mode or owner, symlink entry, hard-linked entry, fake server reporting another `socket_path` → excluded with no further command | — |
| T-ADMIT | With `TMUX_PROVEN_VERSIONS` empty, a fake server never receives any command, including first contact | Mutation: send first contact before the version check |
| T-HOOKS | A fake server reporting any listed hook → `ineligible_hooks`; no snapshot or input spawned | — |
| T-SANITIZE | OSC 8/52/0/2, DA/DSR/CPR, mouse and paste-mode switches, C0 removed; SGR kept; a URL is not a link | — |
| T-RETAIN | After a session with marker output, no file under cockpit state, rrxd state or logs contains the marker; error bodies contain no marker | — |
| T-INFER | Inferred waits come only from the latest visible-screen observation; a matched prompt that scrolled off or was answered clears on the next observation; inference is always labelled `inferred` | Mutation: keep the last match until TTL |
| T-ATTR | A pane in a Task's worktree gets no `runtime` Goal/Issue on the pane; same path with different root commits → `unregistered`; two matching Projects → `ambiguous`; moved worktree → binding `stale` | — |
| T-BIND-CAS | Stale Project/Goal version, foreign Goal, mismatched identity, `Absent` with a Live binding, `Record{id, version}` against a cleared-and-recreated binding with an equal version → typed refusal, preimage unchanged | Mutation: compare version without id |
| T-BIND-CONFIRM | A target or worktree change between the printed confirmation and commit → `changed_while_confirming`, nothing sent | Mutation: skip the post-`y` re-check |
| T-RRXD | Bindings do not change admission, occupancy or Task scheduling | — |
| T-SCHEMA18 | 17 → 18 preserves existing rows; 17 binary refuses an 18 Store; layout and writer-guard tests pass | — |
| T-GHOSTTY-CLOSED | Two enum variants; embedded scripts contain no forbidden verb or token; invalid id never reaches argv; the focus script checks the exact id count itself | Mutation: add a verb or a variant |
| T-BIND-NET | rrxd binds no AF_INET/AF_INET6; the cockpit refuses a non-`127.0.0.1` bind address | — |

Sandbox note: at the baseline the existing in-process pure-read tests ran 13 of
14 (the Driver case stopped at managed Registry installation) and an endpoint
test stopped at Unix `bind` with EPERM. Tests that bind sockets run through §18.2.
Neither observation is a statement about rrxd release behaviour.

### 18.2 `scripts/test-outside.sh` (single outside entry)

The first unit that needs it (#118 or #119) creates it; later units add names.
The entry MUST:

- be run as `/bin/bash <repo or worktree>/scripts/test-outside.sh [name …]` and
  work with `/bin/bash` 3.2 (no associative arrays, no `${var,,}`, no `mapfile`);
- wrap everything in `main() { … }` with `main "$@"; exit $?` as the last line;
- derive the repository root from `BASH_SOURCE[0]` and `cd -P` to it before
  running anything or using a relative path, and stop if that fails; prepare
  output and temp directories only with absolute paths; stop if `HOME` or
  `TMPDIR` is not absolute;
- accept 0–8 arguments, each matching `^[A-Za-z0-9][A-Za-z0-9_.:=/-]{0,127}$`
  without `..`, and each in the fixed name list below; any other name, or zero
  names, prints the list and exits 2; never pass an argument to a tool as an
  option or command;
- call only tracked files and fixed tools (`cargo test -p rrx --locked … -- --ignored --test-threads=1`,
  the fixed tmux path, `/usr/bin/osascript` for Ghostty names), with the four
  GitHub token variables removed by `env -u`;
- read no secret (`.env`, keys, tokens, credential stores) and connect only to
  `127.0.0.1` and temporary local sockets it created (Ghostty names also send
  Apple Events to the local Ghostty app, nothing else);
- use no heredoc, here-string or `$"…"`;
- create temporary directories with `mktemp -d "$TMPDIR/rrx-o.XXXXXX"`, keep
  socket paths under 104 bytes, and remove only what it created;
- write logs under `.rrx/test-outside/<name>/` and print the log path and a
  final `PASS`/`FAIL` per name.

| Name | Runs | Unit |
| --- | --- | --- |
| `rrxd-endpoint` | Endpoint and protocol tests that bind Unix sockets (T-A-PROTO) | #119 |
| `cockpit-tmux-qualify` | B1, B2, P-T1, P-T2, P-T5, P-T6 on an isolated tmux server (`-S <temp>/s -f /dev/null`) | #118 |
| `cockpit-ghostty-qualify` | B3, P-G1–P-G5; needs the operator's GUI session and the operator's own Automation consent action | #118 |
| `cockpit-tmux-adapter` | P-T3, P-T4, P-T7, P-T8, P-T9 through the product adapter on an isolated server | #120 |
| `cockpit-serve` | Listener tests that bind `127.0.0.1` (T-HOST, T-ORIGIN, T-AUTH over a real socket, T-BIND-NET) | #121 |
| `cockpit-accept` | Product-path fixtures for #123: isolated tmux server, two temp repos registered as Projects in a temp rrxd state, cockpit serve; prints the canonical URL and stays up until interrupted or a fixed timeout | #123 |

Fixture panes record received bytes byte-exactly (raw terminal mode, a
recorder writing to a file in the temp directory). Only the harness creates and
kills its own isolated server; the product code never does.

### 18.3 Real-machine conditions (status of every item: **not run**)

All results go to `doc/verification/issue-<n>.md` with tool versions, tool
binary SHA-256, rrx source commit, harness hash and synthetic fixtures only.

| ID | Question / condition | Adopt if | Otherwise |
| --- | --- | --- | --- |
| B1 | Can first contact or a guarded template run user code through hooks or `command-alias`? Isolated server with `command-alias` shadowing each template's command names to a marker-writing command, and `set-hook -g` on every `after-*`, `command-error` and client hook. **Positive control first:** a non-product command known to trigger each trap writes its marker. Then run every product argv from `src/cockpit/tmux/template.rs` once, and repeat with a concurrent mutator toggling aliases and hooks during a loop of guarded commands | Every positive control writes its marker, and zero markers for every product argv in both runs | A missing positive marker → run invalid (fix the harness, rerun; never counted as pass). Any product marker → §19.1 branch B1 |
| B2 | Two fixture panes; cohorts with a concurrent mutator each: `respawn-pane`, `kill-pane`, `kill-server` + new server at the same path, `synchronize-panes` toggle (window, pane), copy-mode enter, `select-pane -d`. Each cohort mixes deliveries whose identity matches and deliveries that must not match (10,000 deliveries per cohort, P-T5). Snapshot and tail isolation run separately: no frame or tail from a new generation or another pane under the old identity | In every cohort ≥ 1 matching delivery arrives byte-exactly at the target **and** zero bytes reach any non-matching pane or new generation; snapshot/tail isolation holds. A run that refuses everything fails | §19.1 branch B2 |
| B3 | Ghostty quit: run list and focus, record the process list before and after; quit/restart Ghostty during a loop of both scripts; two windows/tabs with synthetic titles: focus each by id and confirm the frontmost id (list output + screenshot); stale id; relaunch and check id reuse; consent prompt appears only after Discover | No Ghostty process started by any script; exact terminal frontmost every time; stale → `stale` with no focus change; ids not reused | §19.1 branch B3 |
| B4 | Qualification route: the #118 and #120 harnesses are `#[cfg(test)]` `#[ignore]` tests that inject the measured version; they record tool binary hash, version string, rrx commit and harness hash. A version is added to `TMUX_PROVEN_VERSIONS` / `GHOSTTY_PROVEN_VERSIONS` only in the change that records passing B1, B2, P-T1–P-T9 (tmux) or B3, P-G1–P-G5 (Ghostty). Then #123 runs the product path of a build containing the version | Fixture route passes; product path passes (§18.4 and P-T10–P-T12, P-C1–P-C2, Ghostty no-launch and exact focus, two-Project delivery, reconnect, unauthorized/stale refusal); a release build contains no override (a unique marker string of the test-only override is absent from the release binary) | Version stays or is removed; nothing is enabled by the fixture route alone |
| P-T1 | `tmux -N` with each template against an absent socket starts no server and fails typed | — | §19.1 P-T1 |
| P-T2 | `synchronize-panes` on at window level / pane level / both / via `pane_synchronized`: the guard refuses and no sibling receives a byte; off: only the target receives | — | Input disabled (§19.1 B2) |
| P-T3 | The hooks in §10.2 are the complete set firing for the templates; a server with none fires no user hook during observation or input | — | Extend the list or keep servers ineligible |
| P-T4 | `#{socket_path}` reports the bind path, including via hard link or symlink | — | Discovery limited to link count 1 and alias detection by dev/ino |
| P-T5 | = B2 stress | — | Input disabled |
| P-T6 | Pane ids not reused within a server lifetime (create/kill 10,000 panes) | — | §19.1 P-T6 |
| P-T7 | `send-keys -H` delivers bytes 0x00–0xFF exactly | — | ASCII-only input (§9.5) |
| P-T8 | Frames reproduce the visible screen across alternate screen and resize; pane text cannot forge the nonce line | — | View `approximate` (RC4 not met while approximate) |
| P-T9 | A `COCKPIT_INPUT_FRAME_BYTES` frame fits the client message limit | — | Lower the constant |
| P-T10 | Observation at the §15 intervals does not change `session_attached`, client lists, window size, or trigger `destroy-unattached`; a Ghostty tmux client keeps working with unchanged size | — | Not accepted |
| P-T11 | Two Projects (two temp repos, one pane each on one server): input granted to A reaches only A byte-exactly; B stays empty; grouping correct | — | Not accepted |
| P-T12 | Close tab, kill Chrome, kill cockpit, reconnect: panes keep `pane_pid`; no byte replayed; a new grant is required | — | Not accepted |
| P-G1–P-G4 | Pinned Ghostty exposes list and an exact focus verb by stable id; ids not reused after relaunch; denied/not-determined consent detectable without prompting outside Discover; focus brings exactly the chosen terminal forward | — | §19.1 B3 |
| P-G5 | Measure the quit/relaunch window between `is running` and `tell` within B3 | — | Any observed launch fails B3 |
| P-C1 | Chrome sends `Origin` on same-origin POST and WS to `127.0.0.1`; the fragment never appears in requests or logs; `sessionStorage` is port-scoped | — | Not accepted |
| P-C2 | A page on another local port cannot `fetch`/WS the cockpit | — | Not accepted |

A condition not run is reported as **not proven**, never as passed.

### 18.4 Headed Chrome verification (#123; product path)

Synthetic markers and the `cockpit-accept` fixtures only, screenshots for each:

1. `rrx cockpit open`: both Projects, worktrees, panes and source labels visible;
   `localhost:<port>` shows the static 421 page.
2. View pane A: frames update; typing does nothing; input control disabled.
3. `rrx cockpit open --allow-input`, grant, type a marker: it appears in A (and
   in a Ghostty `tmux attach` client of that fixture server), not in B.
4. Revoke: input disabled immediately; the next key does not arrive.
5. Regrant on the same tab, then send a frame carrying the old grant id (DevTools):
   refused; the new grant's input arrives.
6. Two tabs on A and B with grants; `rrx cockpit revoke --all` while typing in
   both: no key arrives after the revoke in either pane.
7. Toggle `synchronize-panes` on from Ghostty: the next input is refused with
   `target_stale`; B receives nothing.
8. Kill and respawn pane A: the view shows `target_stale` and clears; no byte
   reaches the new process; no frame from the new process is shown.
9. Cross-origin page on another port: fetch/WS refused.
10. Close the tab, reopen with a new launch code: the Ghostty session is
    uninterrupted; no grant exists.
11. Ghostty: Discover prompts only then; deny → typed message; allow → list;
    Focus brings the exact terminal forward; no input control; no Ghostty launch
    when it was quit.
12. `rrx cockpit bind`: the binding appears as `operator_confirmed`; the browser
    has no bind control.

### 18.5 Regression

`scripts/local-ci.sh` at each unit's final SHA, plus the reader, endpoint,
transport, control and Project CLI tests of §16.2, recorded with command, SHA,
counts and outcome in `doc/verification/issue-<n>.md`.

---

## 19. Implementation units

### 19.1 #118 Real-machine pre-qualification

| Item | Content |
| --- | --- |
| Prerequisites | None. Independent of #119 |
| Files | `src/cockpit/mod.rs` (module, not wired to the CLI), `src/cockpit/limits.rs`, `src/cockpit/tmux/template.rs` (pure argv builder, grammars, §10.6–§10.7), `src/cockpit/ghostty/list.applescript`, `src/cockpit/ghostty/focus.applescript`, `src/cockpit/ghostty/scripts.rs` (`include_str!`), `src/cockpit/qualify.rs` (`#[cfg(test)]`, `#[ignore]` harness), `scripts/test-outside.sh` (`cockpit-tmux-qualify`, `cockpit-ghostty-qualify`), `doc/verification/issue-118.md` |
| In-process tests | T-TMUX-CMDSET, T-TMUX-GUARD, T-GHOSTTY-CLOSED (each with its mutation) |
| Real-machine | B1, B2 (incl. P-T2, P-T5), P-T1, P-T6, B3 (incl. P-G1–P-G5), all through the product template module, so the qualified argv is the product argv |

Branches when a condition is not met (no condition has been run yet):

| Result | Stop | Ask the operator |
| --- | --- | --- |
| A B1 positive control did not fire | Nothing beyond the run; the run is invalid | — (fix the harness and rerun) |
| B1: any product argv wrote a marker | All tmux I/O: #120 tmux part, #121 pane view and input, #123. tmux stays filesystem-only listing (`not_admitted`). RC1 (tmux grouping), RC4, RC5 not met | Whether to start a new design round for an independent admission mechanism, or to defer the release |
| B2 / P-T5 / P-T2: any byte to a non-matching pane or new generation, or a cohort with no matching delivery | Input path (#120 input, #121 grant/input). No fallback to check-then-send. View may continue only if the snapshot/tail isolation part passed. RC4, RC5 not met | Whether to redesign the input guard or defer the release |
| P-T1: `-N` started a server | All tmux I/O for that version | Whether another tmux version should be qualified |
| P-T6: pane id reused | Input path | Whether to redesign pane identity |
| B3 / P-G1–P-G5: launch observed, wrong focus, id reuse, no exact verb, or prompt outside Discover | Ghostty part of #120 and #121 for that version. RC1 (Ghostty) and RC4 (Ghostty focus) not met | Whether another Ghostty version or a different focus mechanism should be designed |

The operator's answer is recorded in the Issue before any stopped work resumes.
A stopped path stays compiled-out of eligibility (empty proven list), never
"enabled with a warning".

### 19.2 #119 rrxd projection and client sweep

| Item | Content |
| --- | --- |
| Prerequisites | None |
| Files | `src/runtime/control.rs`, `src/runtime/control/cockpit.rs`, `src/state/runtime/cockpit.rs`, `src/state/runtime/mod.rs`, `src/state/runtime/read.rs` (visibility only), `src/state/runtime/goals.rs:321` (constant), `src/cli/transport.rs`, `src/cockpit/projection.rs`, `src/cockpit/limits.rs`, `scripts/test-outside.sh` (`rrxd-endpoint`), `doc/design/master/architecture.md`, `doc/verification/issue-119.md` |
| Tests | T-A-PURE, T-A-NORECONCILE, T-A-PAGE, T-A-WORK, T-A-SCOPE, T-A-BOUND, T-A-TYPES, T-A-WAIT, T-A-PIPE, T-A-PRIVATE, T-A-ROUTE, T-A-COMPAT, T-A-PROTO, T-A-SCHEMA, T-SWEEP, with the §18.1 mutations |
| Real-machine | `rrxd-endpoint` through §18.2 only (Unix socket bind). No tmux, Ghostty or Chrome |

### 19.3 #120 tmux and Ghostty adapters

| Item | Content |
| --- | --- |
| Prerequisites | #118 merged with its recorded results. Only passing parts are made eligible; failing parts follow §19.1 |
| Files | `src/cockpit/tmux/{spawn,discover,admission,identity,guard,observe,snapshot,input}.rs`, `src/cockpit/sanitize.rs`, `src/cockpit/ghostty/{adapter,plist}.rs`, `src/cockpit/limits.rs` (proven versions), `scripts/test-outside.sh` (`cockpit-tmux-adapter`), `doc/verification/issue-120.md` |
| Tests | T-TMUX-ENV, T-SOCK, T-ADMIT, T-HOOKS, T-UNKNOWN, T-STALE, T-SANITIZE, T-INFER, T-GHOSTTY-CLOSED (adapter level), each with a fake spawner and its mutation |
| Real-machine | P-T3, P-T4, P-T7, P-T8, P-T9 via `cockpit-tmux-adapter`; then the B4 change adding the qualified versions |

### 19.4 #121 Loopback server and UI

| Item | Content |
| --- | --- |
| Prerequisites | #119 (snapshot), #120 (adapters; disabled paths still compile and show their typed state) |
| Files | `src/cockpit/server/{listener,http,ws,auth,authority}.rs`, `src/cockpit/assets/` (app, vendored xterm.js), `src/cli/` (`serve`, `open`, `sessions`, `revoke`), `Cargo.toml`, `Cargo.lock`, `scripts/test-outside.sh` (`cockpit-serve`), `doc/design/master/architecture.md`, `doc/verification/issue-121.md` |
| Tests | T-HOST, T-ORIGIN, T-AUTH, T-NOCRED, T-SEP, T-NOAUTO, T-COMMIT, T-GRANT-RACE, T-RETAIN, T-BIND-NET, with their mutations |
| Real-machine | `cockpit-serve`; P-C1 and P-C2 in headed Chrome against synthetic data |

### 19.5 #122 Association, state and bindings

| Item | Content |
| --- | --- |
| Prerequisites | #119, #120 (identities), #121 (cockpit CLI socket) |
| Files | `src/state/` schema 18, migration and binding writer, `src/runtime/control.rs` (`TerminalBinding*`, protocol 16), `src/cli/transport.rs`, `src/cockpit/assoc/{worktree,matching,state}.rs`, `src/cockpit/local_socket.rs`, `src/cli/` (`bind`, `unbind`), `doc/design/master/architecture.md`, `doc/verification/issue-122.md` |
| Tests | T-ATTR, T-BIND-CAS, T-BIND-CONFIRM, T-RRXD, T-SCHEMA18, T-GIT-ENV, T-INFER (state labels), protocol tests re-run for 16 |
| Real-machine | Git probes run in-process on temporary repositories; no outside entry needed unless a test binds a socket (then `cockpit-serve`) |

### 19.6 #123 Real-machine acceptance

| Item | Content |
| --- | --- |
| Prerequisites | #118–#122 merged; qualified versions present in the proven lists (B4) |
| Files | `scripts/test-outside.sh` (`cockpit-accept`), `doc/verification/issue-123.md` |
| Real-machine | P-T10, P-T11, P-T12, P-C1, P-C2, Ghostty no-launch and exact focus on the product path, §18.4 steps 1–12, release-binary override check |
| Not met | Any failure → release not accepted; record the failure; remove the affected version from the proven list if the failure is in a qualified path; the operator decides the next step. No exemption is written into RC1–RC6 |

---

## 20. Finding dispositions

### 20.1 Round 3 (Sol/high)

| # | Finding | Exists in code? | Closure | Test |
| --- | --- | --- | --- | --- |
| A1 Medium | Cursor advanced past a `pack` cut skips Projects | Yes: `pack` returns a prefix (`src/state/runtime/read.rs:46–65`); the previous draft advanced to the last scanned id | Cursor = last final row; lookahead never consumed; zero-row pages advance only past `Removed` rows (§5.3 steps 7–8) | T-A-PAGE |
| A2 Medium | Per-poll SQL work unbounded | Yes: unbounded `count(*)` per Goal (`read.rs:596–600`); first Goal exempt from the Task budget (`read.rs:601`); correlated count in `PROJECT_GOALS_PAGE_SQL` (`read.rs:692`); `scoped_tasks` counts and sums before refusing (`goals.rs:318–323`); reads are synchronous under the Store lock (`src/runtime/control.rs:755–765`) | The cockpit no longer calls `AttentionQueue`, `ProjectGoals`, `GoalTasks`; own readers with the inventory `LIMIT` inside the aggregate and per-request bounds (§5.6, §5.9) | T-A-WORK (work counter, not query plan) |
| A3 Medium | Item cursor or stale observation can show "no wait" | Yes: `Item` is a position inside a Goal (`read.rs:579–623`); `ScannedThrough` covers a whole Goal (`read.rs:640–643`); waits depend on Goal state and readiness/quota rows (`waiting.rs:10–16`, `:35–60`) | Waits computed per Task row in the same transaction; no queue cursor; precedence for combined facts; freshness TTL; unread Tasks `unknown` (§5.7, §6.4) | T-A-WAIT |
| A4 Medium | Pipeline `held` and Tasks under terminal Goals lost | Yes: `held` → `WaitingHuman` with stored state unchanged (`src/state/execution/pipeline/tests/b9.rs:150–192`, `status.rs:211–214`); queue keeps terminal-Goal Tasks (`read.rs:851–853`); previous sweep skipped terminal Goals | Per-Task pipeline run state; `PipelineHeld` is a human reason; header `pipeline_held`; every Goal's Tasks read (§5.6–§5.7, §6.2) | T-A-PIPE |
| A5 Medium | Retry/cache rules do not guarantee freshness or bounds | Yes: Session writes do not bump the Task version (`src/state/execution/sessions.rs:4`, `:214`); no parent for the global queue | No `TaskSessions` read; rotation retries at each turn; only completed scopes published; one partial scope held; children of absent parents dropped (§6.2–§6.3) | T-SWEEP |
| A6 Medium | Invalid stored values vs wire contract | Yes for the Project writer having no body bound (`src/state/mod.rs:500–513`; `schema.sql:5` only `json_valid`). The `true`/`1` `typeof` behaviour is the reviewer's in-memory SQLite measurement; this writing did not run SQLite. The closure does not depend on it | Identity fields read only by typed serde decode with index comparison; unreadable Projects returned `Withheld` and never traversed (§5.3 step 6, §5.4) | T-A-TYPES |
| A7 Medium | `max_tasks` and operations reach the cockpit | Yes: `ProjectLimitUnsupported { stored }` and operations (`read.rs:793–801`, `:877–878`), asserted by `src/runtime/installation/tests/read_surface.rs:796–806` | No `AttentionQueue`; value-free `CockpitWaitReason`; key-path allowlist (§5.2, §5.8) | T-A-PRIVATE |
| A8 Low | Connection and failure classes differ from the API | Yes: `Hello` has no `request_id` (`src/cli/service.rs:204–207`); UUID per request (`src/cli/client.rs:9`); `Rejected` → generic error (`client.rs:27–30`); `Invalid` covers refusal and timeout (`src/cli/endpoint.rs:293–294`); one permit per connection (`service.rs:189–197`) | §6.1 table: request id source, deadline over discovery+`Hello`+request, `rrxd_unavailable` not split, typed `Rejected` | T-SWEEP (fake transport labels) |
| B High | Grant races missing from the stop conditions | Yes (design gap): the earlier commit path held a per-target lock across the spawn; acceptance had only a simple revoke | One authority lock, never across I/O; `grant_id` on every input frame; global revoke ordered against all targets; snapshot/tail isolation required (§9.5, §10.5) | T-GRANT-RACE, B2, §18.4 steps 5, 6, 8 |
| B Medium | First contact and qualification must be tied to the test path | Yes (design gap) | Positive controls in B1; harness uses the product template module; B4 two stages with a release-binary override check; product path includes P-C1/P-C2, Chrome, Ghostty, two Projects; RC statement that disabled paths do not meet §4.1a (§18.3, §19.1, requirements §2) | B1, B4, #123 |
| B Low | Referenced design files absent from review material | Yes: the references pointed to untracked files | This tracked design is self-contained and is the single source; untracked material is history only (header table) | — |

### 20.2 Rounds 1–2 (still closed)

| Topic | Section |
| --- | --- |
| Sync fan-out, delivery-time identity, generation and mode checks | §10.6, B2, P-T2 |
| No attach / control mode / server start; hooks; closed commands; Ghostty verbs | §10.1–§10.2, §10.7, §12.1, B1, P-T1, P-T3 |
| Commit point, per-connection grants, unknown is final | §9.5 |
| One canonical origin, POST APIs | §9.1–§9.2 |
| Pure bounded projection, field sources | §5, §8.1 |
| Human vs system waits; repository identity matching | §5.7, §8.2–§8.3 |
| CLI-only binding mutation with CAS, refresh before commit | §7 |
| Whole-screen frames; socket ownership; sanitising; retention | §10.2, §10.5 |
| Protocol, schema and asset versions | §11 |
| Inference from visible screen only, stale inference cleared | §8.4, T-INFER |
| 421 body and retention consistency | §9.1, §10.5 |

## 21. Proposed sentence for the product requirements (not applied)

For `doc/requirements/product-requirements.md` §4.1a, after "Serve the cockpit on
loopback.":

> The cockpit is a separate client process of rrxd and is the only component
> that listens on `127.0.0.1`; rrxd itself keeps no TCP listener (issue-81 R2.1).

This Issue does not edit the product requirements; the sentence is applied only
if the owner approves it.
