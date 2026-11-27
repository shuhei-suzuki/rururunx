# Issue 117 design: local development cockpit

| Item | Value |
| --- | --- |
| Requirements | `doc/requirements/issue-117-cockpit-requirements.md` (RC1–RC6, AC1–AC20, Q1–Q9); product requirement §4.1a |
| Baseline | `ba268e5720c6148d408e1ae9ba1f98bde823bbcd` |
| Status | Design. This file is the single tracked source for Issue 117 and its children #118–#123. Earlier draft rounds were untracked review material and are not normative |
| Verification state | **Nothing has been run on a real tmux, Ghostty or Chrome.** Every terminal and browser behaviour in this file is a condition to be proven (§18.3–§18.4). Observed on the development Mac (observation only, not a qualification): tmux 3.8, Ghostty 1.4.0 |

Normative words are MUST / MUST NOT. "Cockpit" is the new loopback process
`rrx cockpit serve`. "rrxd" is the existing runtime service. File paths are
relative to the repository root; `crates/rrx/src/` is abbreviated `src/`.

Use context (Q8): the cockpit runs only on the operator's own Mac, for that
operator, never remotely. Browser-side attackers (other origins, other
localhost ports, DNS rebinding) are defended against in full. Other OS users and
other local processes get only the minimal limits named in §9 and §17.

---

## 1. Decisions

| # | Decision |
| --- | --- |
| D1 | The cockpit is a separate same-UID client process of rrxd, in the same `rrx` binary. It listens only on `127.0.0.1`. rrxd binds no AF_INET/AF_INET6 socket (Q1) |
| D2 | The cockpit reads rrxd only through three new pure, paged readers: `CockpitProjects`, `CockpitGoals`, `CockpitTasks` (§5). It does not reuse `ProjectList`, `ProjectStatus`, `ProjectGoals`, `GoalTasks`, `TaskSessions`, `AttentionQueue`, `ResolveProject` or `GoalStatus` (§5.1) |
| D3 | Displayed state is one of `active`, `waiting_for_human`, `stopped`, `failed`, `unknown`, with one value-free reason. rrxd-side state is derived only from stored Goal and Task state and a scope-equal pipeline run, in the same read transaction as the row. `observe`, `workflow_wait`, `task_facts`, quota, capacity, readiness and scheduler rows are not read (§5.7, Q9) |
| D4 | Model is `unavailable` (Q2). PR details are `unavailable` (Q3). No provider events for external sessions (Q4). Delivery record is a memory ring only (Q5). Limits are start values (Q6, §15) |
| D5 | tmux is reached only by one-shot `tmux -N -S <socket>` command clients. No attach, no control mode, no server start. A server receives a command only after the operator admitted its current generation with `rrx cockpit admit` (§10.2, Q7) |
| D6 | Every tmux command after first contact is one server-side guarded `if-shell -F` command whose result is proven by a begin and an end nonce line (§10.6) |
| D7 | Browser authority (view session, input grant) is cockpit-local and never becomes rrxd authority. One authority lock orders every check-and-commit against every invalidation; it is never held across subprocess I/O. A revocation completes only after the in-flight deliveries of the revoked grants have outcomes (§9.5) |
| D8 | Bindings are mutated only from the local CLI path, with compare-and-set on record id, version and target, and on the confirmed Project and Goal versions (§7) |
| D9 | Shipped proven-version lists for tmux and Ghostty start empty. A version enters only with a recorded qualification (§18.3, B4) |
| D10 | When unsure, the cockpit shows `unknown` with a typed reason, or refuses. It never shows "no wait", "linked" or "delivered" without a source |
| D11 | Ghostty is addressed only through the one qualified Ghostty process found by process id; scripts never name the application (§12) |

## 2. Invariants

| ID | Invariant |
| --- | --- |
| I1 | rrxd is the only authority for Project, Goal and Task state. The cockpit never writes the Store and holds no authoritative state |
| I2 | A discovered terminal stays externally owned. Nothing in the cockpit or rrxd launches, attaches to, resumes, stops, signals, kills or settles it, or starts a tmux server |
| I3 | Nothing in the cockpit can mint Task, Session, Driver or Workflow authority |
| I4 | rrxd binds no AF_INET/AF_INET6 socket. Only the cockpit listens, on `127.0.0.1` |
| I5 | rrxd projection: no credential, environment value, rrxd token, native ref, `max_tasks` value, operation candidate, Record or audit data is returned to the cockpit or the browser. Authentication: launch codes and view tokens appear only in the messages that carry them. Terminal display: frames carry screen text and an opaque target token only (AC7) |
| I6 | Input comes only from an explicit operator action in a granted pane view. Discovery, viewing, binding, admission and reconnect never grant input |
| I7 | No browser request carries tmux command text, shell text, script text, a socket path, a pane ID, an executable path or an rrxd `ControlAction` |
| I8 | A delivery is refused before dispatch, dispatched once, or `unknown`. An `unknown` delivery is never replayed |
| I9 | Every cockpit rrxd read has a constant upper bound on index rows examined, bodies fetched, body bytes and decoded bytes, independent of Store size and of rows outside the scope (§5.9) |
| I10 | No tmux command reaches a server generation the operator has not admitted (§10.2) |

## 3. Architecture

```text
 Chrome tab ──HTTP POST / WS──▶ rrx cockpit serve (same UID, 127.0.0.1:<port> only)
   origin http://127.0.0.1:<port>     │ rrxd client: one Unix connection per request (§6.1)
                                      │ tmux: one-shot `tmux -N -S <sock>` to admitted servers (§10)
                                      │ Ghostty: libproc lookup + two embedded JXA files by pid (§12)
                                      │ Git: bounded read-only rev-parse / rev-list (§8.2)
 rrx cockpit open|sessions|revoke|admit|unadmit|bind|unbind ──cockpit private Unix socket, peer UID──┘
```

`rrx cockpit serve` runs in the foreground and never starts rrxd. If rrxd is
absent or unavailable (§6.1), the dashboard shows the typed state and still
lists terminals, ungrouped and without binding operations. A cockpit crash
cannot affect rrxd epochs or ownership (issue-81 R3.1). A cockpit restart ends
all sessions, grants and admissions.

New code lives under `src/cockpit/`. rrxd-side additions live in
`src/runtime/control/cockpit.rs` (wire types) and `src/state/runtime/cockpit.rs`
(Store readers).

## 4. Authority separation

| Authority | Held by | Grants | Never grants |
| --- | --- | --- | --- |
| View session | A tab that exchanged a CLI-issued launch code | Overview, one pane snapshot stream per WS, Ghostty discover/focus | Input, admission, bindings, any rrxd write |
| Input-eligible session | A tab whose launch code came from `rrx cockpit open --allow-input` | May create a per-connection grant by an explicit click (§9.5) | Admission, bindings, rrxd writes |
| Input grant | One WS connection + one exact pane identity + one grant id | Guarded delivery to that pane only | Anything after the connection closes, the identity changes, the grant is replaced, expires or is revoked |
| Local CLI operator | Same UID on the cockpit socket | Issue/revoke browser sessions; admit/unadmit tmux servers; set/clear bindings | Input; grants |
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
| `task_facts`, `observe`, `workflow_wait` (internal) | `workflow_wait` counts `audit` rows by `json_extract` with no scope column and walks the Workflow body with `json_each` (`src/state/runtime/waiting.rs:249–254`); `observe` turns errors into `Held` (`waiting.rs:28`), which `wait_fact` drops (`read.rs:1059`); `task_facts` turns a Workflow error into a Workflow wait (`read.rs:1015`) | Not called by the cockpit readers. System waits are not projected (Q9) |

These readers, their DTOs and their tests stay unchanged (AC1).

### 5.2 Wire types (`src/runtime/control/cockpit.rs`)

All new types are `#[serde(deny_unknown_fields)]`; new enums are `snake_case`.
Embedded existing enums (`ProjectState`, `GoalState`, `TaskState`) keep their
existing `SCREAMING_SNAKE_CASE` representation (`src/domain.rs:58–63`). T-A-WIRE
fixes the JSON of every new type.

```rust
// ControlAction (new)
CockpitProjects { after: Option<CockpitCursor>, maximum: usize }
CockpitGoals    { project: ProjectId, after: Option<CockpitCursor>, maximum: usize }
CockpitTasks    { project: ProjectId, goal: GoalId,
                  after: Option<CockpitTaskCursor>, maximum: usize }

pub struct CockpitKey(String);   // stored primary-key text, ≤ COCKPIT_KEY_BYTES; opaque to the client
pub struct CockpitCursor     { epoch: u64, after: CockpitKey }
pub struct CockpitTaskCursor { epoch: u64, goal_version: u64, after: CockpitKey }

// ControlResponse (new)
CockpitProjectPage { epoch: u64, rows: Vec<CockpitProjectRow>, invalid_rows: u32,
                     next: Option<CockpitCursor> }
CockpitGoalPage    { project: ProjectId, epoch: u64, rows: Vec<CockpitGoalRow>,
                     invalid_rows: u32, next: Option<CockpitCursor> }
CockpitTaskPage    { project: ProjectId, goal: GoalId, epoch: u64, goal_version: u64,
                     header: CockpitGoalHeader, rows: Vec<CockpitTaskRow>,
                     invalid_rows: u32, next: Option<CockpitTaskCursor> }

// UnavailableReason (new)
ReadScopeChanged      // cursor epoch or goal_version is not current
ReadKeyUnrepresentable // a key in the scan is longer than COCKPIT_KEY_BYTES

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
pub struct CockpitGoalFields {
    title: Shown<String>, state: GoalState, accepted: bool, pipeline: bool,
    status: CockpitState, updated_at: i64,
}

pub enum CockpitGoalHeader {
    Readable { state: GoalState, accepted: bool, pipeline: bool, status: CockpitState },
    Unreadable { reason: Withheld },
}
pub struct CockpitTaskRow { id: TaskId, version: u64, body: Shown<CockpitTaskFields> }
pub struct CockpitTaskFields {
    stored_state: TaskState,
    status: CockpitState,
    phase: Shown<CockpitPhase>,
    title: Shown<String>, issue: Option<u64>,
    worktree: Shown<PathBuf>, branch: Shown<String>,
    location_source: CockpitLocationSource,   // task_record | pipeline_run
    updated_at: i64,
}
pub enum CockpitPhase { Stored { name: String }, PipelineStep { kind: CockpitPipelineStep } }
pub enum CockpitPipelineStep { Prepare, Implement, Test, Review, Confirm, Fix, Release }
pub enum CockpitLocationSource { TaskRecord, PipelineRun }

pub struct CockpitState { status: CockpitStatus, reason: CockpitStateReason }
pub enum CockpitStatus { Active, WaitingForHuman, Stopped, Failed, Unknown }
pub enum CockpitStateReason {
    GoalWaitingHuman, TaskWaitingHuman, TaskWaitingApproval, PipelineHeld,       // waiting_for_human
    GoalRunning, TaskWorking, PipelineRunning,                                   // active
    GoalCompleted, GoalCancelled, GoalPaused, TaskCompleted, TaskCancelled,
    TaskMerged, PipelineCompleted, PipelineAbandoned,                            // stopped
    GoalFailed, TaskFailed,                                                      // failed
    GoalUnreadable, GoalNotAccepted, GoalNotRunning, GoalBlocked,
    TaskStateNotClassified, PipelineRunMismatch,                                 // unknown
}
```

`Absent` means the stored value is null. `Withheld` means a stored value exists
and is not shown; no part of it is echoed. `CockpitStateReason` carries no
stored value. One function maps reason → status with an exhaustive `match`, and
T-A-STATE fixes that table.

### 5.3 Common reader algorithm

All three readers are explicit arms in `Runtime::handle_read`
(`src/runtime/control.rs:755–827`), run synchronously under the short Store lock
like the existing S4 readers, and take only `&Transaction` (no Runtime, Git,
filesystem or process handle is reachable from `src/state/runtime/cockpit.rs`).

1. `maximum` MUST be in `1..=COCKPIT_PAGE_MAXIMUM`; otherwise the existing
   untyped refusal (`Rejected`).
2. Open `unchecked_transaction`, call `owner_current(&tx, ingress)`
   (`src/state/runtime/goals.rs:17`), end with `read::finish` (`read.rs:134`,
   visibility widened to `pub(super)`, §16.1).
3. Validate the cursor before any row is read: `cursor.epoch` MUST equal the
   ingress epoch, and for `CockpitTasks` `cursor.goal_version` MUST equal the
   Goal's current version; otherwise `Unavailable{ReadScopeChanged}`. The
   cursor's `after` key MUST exist in the scope (Removed rows included, since
   removal is soft); otherwise `Unavailable{ReadCursorInvalid}`.
4. **Scan.** Read at most `maximum + 1` rows by keyset seek on the stored key
   text, selecting only the key, `length(CAST(key AS BLOB))`, `typeof(version)`,
   `version`, the index columns and `length(CAST(body AS BLOB))`. No body column
   is selected in the scan. A key longer than `COCKPIT_KEY_BYTES` ends the
   request with `Unavailable{ReadKeyUnrepresentable}` (the scope shows
   `refused`; rows of other scopes are unaffected).
5. **Key check.** A row whose key does not parse as the typed id and re-format to
   the same text, or whose `version` is not an integer ≥ 1, is an **invalid
   row**: it is counted in `invalid_rows`, it is not decoded, and it is
   consumed (the cursor may move past it, step 8).
6. **Decode plan.** Walk the first `maximum` valid scanned rows in order. A row
   whose body length exceeds its per-kind cap is `Withheld(TooLarge)` and is not
   fetched. Otherwise it is admitted while the page's fetched bytes stay within
   `COCKPIT_PAGE_DECODE_BYTES`. Every per-kind cap is ≤ the budget, so the first
   row of a page is always admitted. The first row that does not fit ends this
   page; it is not consumed.
7. **Fetch and decode** admitted bodies by primary key with the existing
   `decode` (`src/state/mod.rs:2221`, serde into the stored type). The stored
   types are `deny_unknown_fields` (`src/domain.rs:152`, `:250`, `:300`).
   Decode failure, a duplicate key, a type mismatch, or a body identity field
   that differs from its column (`id`, `version`, and per kind: Project `root`;
   Goal `project_id`; Task `project_id`, `goal_id`, `issue`) →
   `Withheld(Invalid)` for the whole body. Fields are then checked against their
   caps (§5.4–§5.6); one failing field is withheld alone.
8. **Pack and finalise in one walk.** For each consumed row in order: an invalid
   row or a filtered row (a decoded `Removed` Project) is final and the cursor
   moves to its key; a returned row (including a `Withheld` row) is added only if
   the serialised page still fits `READ_PAGE_BYTES` (`read.rs:22`), and then the
   cursor moves to its key. The first row that does not fit ends the page
   unconsumed.
9. `next = Some(cursor)` when the page ended early (decode budget or byte fit),
   or when the lookahead row exists; otherwise `None`. The lookahead row is never
   consumed. A page can contain zero rows with `next` present (a run of invalid
   or `Removed` rows). If `next` would be required but no row was finalised, the
   reader MUST return `Unavailable{ReadProjectionTooLarge}` instead of a page
   without progress. Field caps are chosen so that one row with every field at
   its cap, every character at its worst-case JSON escape, fits
   `READ_PAGE_BYTES` alone (T-A-BOUND), so this guard is unreachable.

This replaces the existing `pack` helper (`read.rs:46–65`) for the cockpit
readers only, because `pack` returns a prefix and gives no "last final row".

### 5.4 `CockpitProjects`

- Scan: `SELECT id, length(CAST(id AS BLOB)), typeof(version), version, root, length(CAST(body AS BLOB)) FROM projects WHERE id > ?1 ORDER BY id LIMIT ?2`
  (`?1` = cursor key or `''`). Primary-key seek, no join. The `root` column is
  read for the body comparison in §5.3 step 7 only when the row is decoded.
- Per-kind cap `COCKPIT_PROJECT_BODY_BYTES`. The Project writer has no body
  bound (`src/state/mod.rs:500–513`), so oversized rows exist in principle.
- A decoded `Removed` Project is filtered (§5.3 step 8). A `Withheld` Project
  is returned with its `id`/`version` only; its state is unknown, so the sweep
  MUST NOT read its Goals (§6.3) and the UI lists it as an unreadable Project.
- `blocked_reason` goes through `public_reason`. `config_ref`, `rule_refs`,
  `environment_refs`, `max_tasks`, `created_at` are not projected.
- `repository_identity` is decoded with the `(PathBuf, Vec<String>)` shape used
  by `git::namespace` (`src/git.rs:459–461`), never recomputed. A non-absolute
  path, an empty, unsorted or over-`COCKPIT_ROOT_COMMITS` list, or a commit
  outside `[0-9a-f]{40}|[0-9a-f]{64}` → `repository: Withheld(Invalid)`.
- Field caps: `name` ≤ `COCKPIT_NAME_BYTES`; paths absolute, UTF-8,
  ≤ `COCKPIT_PATH_BYTES`; `base_branch` ≤ `COCKPIT_BRANCH_BYTES` with no C0/DEL.

### 5.5 `CockpitGoals`

- Scope check: the Project exists (existing untyped refusal otherwise, like
  `ProjectGoals`).
- Scan: `SELECT id, length(CAST(id AS BLOB)), typeof(version), version, length(CAST(body AS BLOB)) FROM goals WHERE project_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3`
  over `goals_by_project (project_id, id)` (`src/state/read_indexes.sql:4`).
- Per-kind cap `COCKPIT_GOAL_BODY_BYTES`. Body decoded as `Goal`; `title`
  ≤ `GOAL_TITLE_BYTES`.
- Per returned row, the Goal status probes of §5.7: `goal_authority` (primary
  key), `goal_execution_profiles` (primary key `goal_id`,
  `src/state/execution/pipeline.sql:2–3`), and the Goal run (§5.6 step 5).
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
   (`src/state/schema.sql:14–25`).
3. **Goal header** (every page). If the Goal body is within
   `COCKPIT_GOAL_BODY_BYTES` and decodes with matching identity: `accepted`,
   `pipeline` and `status` by the probes and rules of §5.7. Otherwise
   `Unreadable`. The client compares headers across the pages of one chain
   (§6.3).
4. **Keys.** `SELECT id FROM tasks WHERE goal_id=?1 AND project_id=?2 AND id>?3 ORDER BY id LIMIT ?4`
   (`?4 = maximum + 1`). `tasks_by_goal` is not ordered by id
   (`schema.sql:25`), so this sorts keys only, at most `COCKPIT_GOAL_TASKS`
   entries after step 2. No index is added.
5. **Rows.** For those keys only, by primary key: `length(CAST(id AS BLOB))`,
   `typeof(version)`, `version`, `issue`, `length(CAST(body AS BLOB))`; then
   §5.3 steps 5–8 with per-kind cap `COCKPIT_TASK_BODY_BYTES`. The decoded
   `Task` (`src/domain.rs:301–324`) MUST match `id`, `project_id`, `goal_id`,
   `version` and the `issue` column. Field caps: `title` ≤ `COCKPIT_TITLE_BYTES`,
   stored phase ≤ `COCKPIT_PHASE_BYTES`, paths ≤ `COCKPIT_PATH_BYTES`, branch
   ≤ `COCKPIT_BRANCH_BYTES`. The Task writer checks only that the title is
   non-empty (`src/state/mod.rs:1874–1877`), so a long title within the body
   cap exists in principle and is withheld alone.
6. **Pipeline probes** per decoded row, only for a pipeline Goal:
   - Run: `SELECT id, goal_id, project_id, state, CASE WHEN length(CAST(worktree AS BLOB))<=?2 THEN worktree END, length(CAST(worktree AS BLOB)), CASE WHEN length(CAST(branch AS BLOB))<=?3 THEN branch END, length(CAST(branch AS BLOB)) FROM pipeline_runs WHERE task_id=?1 AND kind='task'`
     over the partial unique index `pipeline_run_per_task`
     (`src/state/execution/pipeline.sql:49`): at most one index entry for the
     key. No body column. Scope equality is compared in Rust (§5.7).
   - Step (only for a scope-equal `running` run): `SELECT kind FROM pipeline_steps WHERE run_id=?1 ORDER BY seq DESC, attempt DESC LIMIT 1`
     over the primary key `(run_id, seq, attempt)` (`pipeline.sql:115`), the
     same ordering as the existing status reader
     (`src/state/execution/pipeline/status.rs:120–122`). `kind` is a
     CHECK-constrained column; no body.
7. **Status** per decoded row (§5.7).

Accepted and proposed Goals are both readable. Terminal Goals are readable; their
non-terminal Tasks keep their status (the existing queue contract,
`read.rs:851–853`).

### 5.7 Status derivation (`src/state/runtime/cockpit.rs`)

Status is computed for the rows of this page, in this transaction, from these
inputs only: the stored Goal state, `accepted` (`EXISTS goal_authority`),
`pipeline` (`EXISTS goal_execution_profiles` by primary key), the Goal run (by
`pipeline_run_per_goal`, `pipeline.sql:50`, one index entry), the stored Task
state, and the Task run and step of §5.6 step 6. A pipeline run's `task_id` has
no foreign key to `tasks` (`pipeline.sql:34–47`); scope equality is therefore
checked for every run that is read, and a run that is never looked up by a
Task key is never read.

**Goal status** (Goal page rows and the Task page header), first match wins:

| # | Condition | Status | Reason |
| --- | --- | --- | --- |
| 1 | Goal body unreadable | `unknown` | `goal_unreadable` |
| 2 | Goal state `WaitingHuman` | `waiting_for_human` | `goal_waiting_human` |
| 3 | A Goal run exists and (`project_id` differs or `pipeline` is false) | `unknown` | `pipeline_run_mismatch` |
| 4 | Scope-equal Goal run `held` | `waiting_for_human` | `pipeline_held` |
| 5 | Goal state `Completed` / `Cancelled` / `Paused` | `stopped` | `goal_completed` / `goal_cancelled` / `goal_paused` |
| 6 | Goal state `Failed` | `failed` | `goal_failed` |
| 7 | Not accepted | `unknown` | `goal_not_accepted` |
| 8 | Goal state `Analyzing` / `Running` | `active` | `goal_running` |
| 9 | Goal state `Created` / `Blocked` | `unknown` | `goal_not_running` / `goal_blocked` |

**Task status**, first match wins:

| # | Condition | Status | Reason |
| --- | --- | --- | --- |
| 1 | Header `Unreadable` | `unknown` | `goal_unreadable` |
| 2 | A Task run exists and (its `goal_id`/`project_id` differ from the row, or `pipeline` is false) | `unknown` | `pipeline_run_mismatch` |
| 3 | Scope-equal Task run `held` / `running` / `completed` / `abandoned` | `waiting_for_human` / `active` / `stopped` / `stopped` | `pipeline_held` / `pipeline_running` / `pipeline_completed` / `pipeline_abandoned` |
| 4 | Task state `WaitingHuman` / `WaitingApproval` | `waiting_for_human` | `task_waiting_human` / `task_waiting_approval` |
| 5 | Task state `Failed` | `failed` | `task_failed` |
| 6 | Task state `Completed` / `Merged` / `Cancelled` | `stopped` | `task_completed` / `task_merged` / `task_cancelled` |
| 7 | Not accepted | `unknown` | `goal_not_accepted` |
| 8 | Goal state not `Analyzing` / `Running` | `unknown` | `goal_not_running` |
| 9 | Task state `Consulting` / `Planning` / `Implementing` / `Testing` / `Reviewing` / `Fixing` | `active` | `task_working` |
| 10 | Task state `Created` / `WaitingReview` / `WaitingQuota` / `WaitingCapacity` / `WaitingResource` / `ReadyForPr` / `PrCreated` | `unknown` | `task_state_not_classified` |

Rows 9–10 are one exhaustive `match` over `TaskState` with no wildcard arm, so a
new state does not compile until classified. For a scope-equal run, the phase is
the run's latest step kind (`CockpitPhase::PipelineStep`, `Absent` if none) and
the worktree and branch come from the run columns
(`location_source = pipeline_run`, `pipeline.sql:41`); otherwise phase,
worktree and branch come from the Task record. The pipeline run-state mapping
repeats the existing one (`src/state/execution/pipeline/status.rs:211–214`),
except that `running` is shown as `active` with the step kind instead of a
stored Task state the pipeline does not update
(`src/state/execution/pipeline/tests/b9.rs:175–192`).

`active` means: rrxd records a working state under a running, accepted Goal, or
a running pipeline run. It does not claim that an agent is producing output and
does not distinguish system waits (Q9, §17). Terminal activity is a separate,
`inferred` field (§8.3).

### 5.8 Data that never crosses the projection

Project `config_ref`, `rule_refs`, `environment_refs`, raw `blocked_reason`,
`max_tasks`; Goal objective, criteria, constraints, non-goals, source refs,
blockers; Task acceptance criteria, blockers, artifacts, revision,
`next_action`, executor, reviewers, workflow and risk class; every Session field;
`Record.data`, `AuditEvent.data`, Usage, `scheduler_tasks.attention` text;
attention operations and `expected_version`s; Workflow wait details; `next_due`;
quota, capacity and readiness rows (not read); pipeline run and step bodies (not
read). Values failing a cap are `Withheld` with no part of the value.

Projected `base_branch`, `repository`, worktree and branch values are data, not
authority. A consumer re-validates them before use (`git check-ref-format
--branch` before passing a branch to Git, §8.2).

### 5.9 Per-request work bounds

| Reader | Index entries examined | Bodies fetched | Body bytes fetched |
| --- | --- | --- | --- |
| `CockpitProjects` | ≤ `maximum + 1` (+ cursor probe) | ≤ `maximum` | ≤ `COCKPIT_PAGE_DECODE_BYTES` |
| `CockpitGoals` | ≤ `maximum + 1` (+ Project probe, cursor probe) + per row ≤ 3 single-entry probes | ≤ `maximum` | ≤ `COCKPIT_PAGE_DECODE_BYTES` |
| `CockpitTasks` | Goal probe + ≤ `COCKPIT_GOAL_TASKS + 1` (step 2) + ≤ `COCKPIT_GOAL_TASKS` (step 4 sort) + 3 header probes + per row ≤ 3 single-entry probes | Goal + ≤ `maximum` Tasks | ≤ `COCKPIT_GOAL_BODY_BYTES + COCKPIT_PAGE_DECODE_BYTES` |

Decoded bytes equal fetched bytes (serde reads the fetched text once). No probe
reads a row outside the requested scope except the run probes, which visit at
most one index entry each. T-A-WORK measures three counters separately: SQLite
VM steps (progress handler), bodies and body bytes fetched (decode wrapper), and
database pages read (a file-backed test Store with page-cache misses counted).
Whether `length(CAST(body AS BLOB))` reads overflow pages is measured by the
third counter; if it does, the scan's page reads are bounded by `maximum + 1`
times the largest stored body, which is recorded as a residual (§17). Because
each request is bounded, the synchronous Store work that can continue after a
client timeout is bounded by the same table.

---

## 6. Client sweep (`src/cockpit/projection.rs`)

### 6.1 One request

Each rrxd request opens its own connection, strictly one at a time, so the
cockpit holds at most one open connection (`src/cli/service.rs:27`,
`:189–197`).

| Stage | Source | Result label |
| --- | --- | --- |
| `endpoint::discover` (descriptor, connect, `Hello`) under `COCKPIT_DISCOVER_TIMEOUT` → `Absent` (`src/cli/endpoint.rs:292`, `:301`) | No descriptor | banner `rrxd_absent` |
| `discover` → `Invalid` (malformed, mismatched, refused, timed out or another protocol, `endpoint.rs:293–294`), or `COCKPIT_DISCOVER_TIMEOUT` fires | Not distinguished | banner `rrxd_unavailable` ("start or restart `rrx serve` with this binary") |
| `Hello` identity (instance, epoch) differs from the previous request | `discover` → `Valid(identity, ..)` | drop the whole cache, restart from the Projects scope |
| Send and receive on the `Valid` connection under `COCKPIT_REQUEST_TIMEOUT`: timeout or transport error | — | banner `rrxd_unreachable`; every scope is invalidated (§6.4); no rrxd connection for `COCKPIT_TIMEOUT_BACKOFF` |
| `request_id` | A fresh `Uuid::new_v4()` per request, as `src/cli/client.rs:9`; `Hello` carries none (`service.rs:204–207`) | — |
| Response `Rejected` (`src/runtime/control.rs:305`) | The cockpit uses the typed response, not `client::request`, which turns `Rejected` into an error (`client.rs:27–30`) | scope `refused` |
| `Unavailable{ReadScopeChanged}` / `{ReadCursorInvalid}` | §5.3 | scope restarts (§6.3) |
| `Unavailable{ReadProjectionTooLarge}` / `{ReadKeyUnrepresentable}` | §5.6 step 2 / §5.3 step 4 | scope `too_large` / `refused` |

A timed-out read may still complete inside rrxd; it is read-only and bounded
(§5.9). The rrxd handler of a closed connection keeps its permit until its
bounded read ends. During the backoff the cockpit opens no connection, so the
cockpit's permits at rrxd are at most one stale handler plus, after the
backoff, one live request. If the Store lock stays held longer than the backoff,
one more stale permit per backoff is possible (§17).

### 6.2 Scale, order and budget

- Caps (one place, §15): at most `COCKPIT_PROJECTS` Projects, at most
  `COCKPIT_GOALS_PER_PROJECT` Goals per Project and `COCKPIT_CACHE_GOALS` Goals
  in total, at most `COCKPIT_CACHE_TASKS` Tasks in total, and at most
  `COCKPIT_SNAPSHOT_BYTES` of serialised rows held, published and in progress
  together. Rows beyond a cap are not held; the scope or the snapshot is marked
  `truncated` and the UI shows what is missing (count of Projects, or "Goals
  beyond N", or "Tasks not read").
- A **scope** is the Projects list, one Project's Goals, or one Goal's Tasks.
  Each request reads **one page of one scope**. Scopes are served round-robin,
  one page per turn, so no scope holds the sweep while it is long.
- Two lanes: the **focus lane** holds the scopes of the Project named in the
  most recent `/api/overview` request (`focus_project`, a ProjectId, ≤ 1); the
  **rotation lane** holds every other scope. When the focus lane has work, turns
  alternate between the lanes.
- A sweep starts no more often than `COCKPIT_SWEEP_INTERVAL` and stops at
  `COCKPIT_SWEEP_REQUESTS` requests, `COCKPIT_SWEEP_BYTES` response bytes or
  `COCKPIT_SWEEP_DEADLINE`. The next sweep continues where the turn order
  stopped.
- One rotation reads every held scope to `next = None` at least once. With
  `m = COCKPIT_PAGE_MAXIMUM`, the number of pages per rotation is at most
  `ceil(COCKPIT_PROJECTS/m) + COCKPIT_PROJECTS × ceil(COCKPIT_GOALS_PER_PROJECT/m) + COCKPIT_CACHE_GOALS + ceil(COCKPIT_CACHE_TASKS/m)`
  (plus byte-cut pages), and T-SWEEP asserts that bound from the constant names.
  The UI shows each scope's observed time instead of promising a period.

### 6.3 Publication, restarts and retention

- A scope's rows are **published** only when its cursor chain reaches
  `next = None`. Partial rows of in-progress scopes are held within
  `COCKPIT_SNAPSHOT_BYTES`; if the next page would exceed it, the scope's
  partial rows are dropped and the scope is marked `truncated`.
- A Tasks chain adopts the header of its first page. A later page whose header
  differs ends the chain as if `ReadScopeChanged` had been returned.
- `ReadScopeChanged` / `ReadCursorInvalid`: discard that scope's partial rows;
  the scope restarts from its first page at its next turn. After
  `COCKPIT_SCOPE_RESTARTS_UNSTABLE` consecutive restarts it is labelled
  `unstable` (and keeps being retried at its turns).
- `too_large` and `refused` are retried at the scope's next turn.
- Publishing a Projects scope drops every Goals and Tasks scope of a Project
  that is absent, `Removed`, `Withheld` or beyond `COCKPIT_PROJECTS`. Publishing
  a Goals scope drops the Tasks scopes of absent, `Withheld` or truncated Goals.
- `/api/overview` returns the published snapshot in pages of at most
  `COCKPIT_OVERVIEW_PAGE_BYTES` serialised bytes, with an opaque snapshot
  cursor; a cursor from an older snapshot restarts at the first page.

### 6.4 Freshness and display

- Every published scope carries `observed_at`, the time of its first page. Each
  status is shown with its age.
- A published scope is **invalidated** when any of these is seen after its
  `observed_at`: its Goal row is published with a version different from the
  `goal_version` of the Tasks chain; a later read of the scope ends with
  `ReadScopeChanged`, `ReadCursorInvalid`, `refused`, `too_large`, `unstable`
  or `truncated`; or any rrxd timeout or transport error (all scopes). An
  invalidated scope shows every status as `unknown` (`changed_since_observed`
  or `read_failed`) until it is published again. An identity change drops all
  scopes.
- A Task never read, or only in an unpublished scope, is `unknown`.
- Goal status comes from the Goal page row and from the latest published Tasks
  header of that Goal; if they differ, the newer observation is shown with its
  own age. The Goal's human-wait count is the Goal status plus the published
  Task rows with `waiting_for_human`.
- Human waits are counted from `waiting_for_human` only. No system wait is shown.

---

## 7. Terminal bindings (#122; Store schema 18)

### 7.1 Record

```text
TerminalBinding {
  id: BindingId (UUID, never reused), version (bumped on every change),
  project_id, goal: Option<GoalId>, issue: Option<u64>,
  target: TmuxPaneIdentity | GhosttyTerminalIdentity,   // §10.4, §12.3
  worktree: WorktreeKey,                                // §8.2
  confirmed_at, updated_at, state: Live | Cleared
}
table terminal_bindings: id PK, project_id FK projects(id), target_key TEXT
  (canonical JSON of target), version, state, body (json_valid)
unique index on (target_key) WHERE state = 'live'
index terminal_bindings_by_project ON (project_id, id)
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
3. The cockpit re-verifies the target (guarded identity query, §10.6, or the
   Ghostty generation check, §12.3), re-derives the WorktreeKey (§8.2), reads the
   Project and Goal through `CockpitProjects` / `CockpitGoals`, and reads the
   current binding of the same `target_key` through `TerminalBindingList`. The
   CLI prints the target, WorktreeKey, Project id and **version**, Goal id and
   **version**, Issue, and the current binding (`absent` or
   `{id, version, target_key}`), and the digest of that text, then requires an
   interactive `y`.
4. **After `y`, immediately before commit**, the cockpit repeats step 3. If the
   digest differs, it refuses with `changed_while_confirming` and sends nothing.
5. `TerminalBindingSet { request_id, instance, epoch, project, expected_project_version,
   goal: Option<{id, expected_version}>, issue, target, worktree,
   expected: Absent | Record { id, version } }` — the versions are those printed
   in step 3.
6. rrxd refuses with the preimage unchanged unless: the Project is `Registered`
   at `expected_project_version`; the Goal belongs to it at its version;
   `worktree.common_dir` and `worktree.base_root_commits` equal the Project's
   stored identity; and `expected` matches exactly. `Absent` fails if any Live
   binding exists for the same `target_key`. `Record{id, version}` fails unless
   that row is Live at that version **and** its `target_key` equals the
   request's `target_key` **and** its `project_id` equals the request's
   Project. A cleared-then-recreated binding has a new id, so a recycled
   version can never match.
7. `rrx cockpit unbind <binding-id> --expected <version>` → `TerminalBindingClear
   { id, expected_version, expected_target_key }` (soft delete, version bump,
   CAS on id, version and target_key).

No HTTP route mutates bindings. Both writes are object-scoped writes in issue-81
R2.6 terms and pass `HumanIngress::check` (`src/runtime/control.rs:626–635`),
which proves the same UID, instance and epoch and a non-nil request id — not
that the CLI confirmation ran. A same-UID process can send the same rrxd request
directly; it is treated like the CLI, because same-UID processes are trusted
(§17). The CLI-only rule is enforced at the cockpit (no browser route) and by
the CAS preconditions. A filesystem move of the worktree between step 4 and the
commit is not detectable by rrxd; the binding then shows `stale` (§7.3).

`TerminalBindingList { project: Option<ProjectId>, after, maximum }` follows the
§5.3 algorithm; with a Project it seeks `terminal_bindings_by_project`, without
one the primary key.

### 7.3 Display

A binding is `operator_confirmed` only while its target identity and WorktreeKey
re-verify. Otherwise it is `stale`, with the old and current values. It is never
re-pointed silently.

---

## 8. Association, attribution and state (#122)

### 8.1 Source labels

Each displayed field carries exactly one label: `runtime` (an rrxd record),
`operator_confirmed` (a verifying Live binding), `inferred` (a cockpit derivation;
the rule id is shown) or `unknown` / `unavailable` / `ambiguous` (no source, a
typed reason, or several candidates, all listed).

| Field | Allowed sources |
| --- | --- |
| Project / worktree grouping of a terminal | `inferred` (§8.2); `operator_confirmed` |
| Goal, Issue of a specific terminal | `operator_confirmed` only. Inference may suggest a candidate Issue from the branch name, labelled `inferred`, never "linked" |
| Task and Phase of a specific terminal | `runtime`, only when exactly one Task of the terminal's Goal (from its binding) has a location (§5.7) that resolves to the terminal's WorktreeKey root; several → `ambiguous` with the candidates; none or no binding → `unknown` |
| Goal, Phase, Issue, branch of a worktree | `runtime` from the Tasks whose location resolves to the WorktreeKey root (Task record, or the pipeline run for a pipeline Task). One Task → its values; several → `ambiguous` with all candidates |
| Agent of a tmux pane | `inferred` from `#{pane_current_command}` against a fixed list (`claude`, `codex`) |
| Agent of a Ghostty terminal | `unavailable` |
| Model | `unavailable` (Q2) |
| Branch of a terminal | `inferred` from the worktree HEAD probe |
| Last activity / elapsed (tmux) | `inferred` from `#{pane_last_output_time}` (P-T14; `unavailable` if not proven) / `#{session_created}` |
| Last activity / elapsed (Ghostty) | `unavailable` |
| PR | `unavailable` (Q3) |

"Resolves to" compares `(dev, ino)` of the canonicalised projected path and of
the WorktreeKey root, inside the cockpit (never inside rrxd).

### 8.2 Repository and worktree matching

```text
WorktreeKey = { common_dir, git_dir, worktree_root (canonical), root_dev, root_ino,
                base_root_commits (sorted) }
```

- Probe from a pane cwd or a Ghostty working directory:
  `git -C <cwd> rev-parse --path-format=absolute --show-toplevel --git-common-dir --git-dir`,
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
- Every refresh re-derives the key, including after the terminal's cwd changes.
  A change of `git_dir`/`root_ino` → `moved`; of `common_dir`/root commits →
  `mismatch`. Both make bindings `stale`.

### 8.3 Terminal states

| State | Rule |
| --- | --- |
| `waiting_for_human` (`runtime`) | Only on Goals, Tasks and worktrees (§5.7); on a terminal only through a binding |
| `waiting_for_human` (`inferred`) | Terminal-text rule match on the visible screen (§8.4). Always labelled `inferred` with rule id and `observed_at`; never merged with a runtime status |
| `active` / `stopped` / `failed` (`inferred`) | `pane_dead` + `pane_dead_status` (stopped / failed); output within `COCKPIT_ACTIVE_WINDOW` by `pane_last_output_time` (active) |
| `unknown` | No observation, observation older than `COCKPIT_OBSERVATION_TTL`, timeout, server not admitted or admission expired |

### 8.4 Observation without an open view

Every `COCKPIT_OBSERVE_INTERVAL`, per admitted server: one guarded
`list-panes -a -F <fixed format>` (no content). For at most `COCKPIT_TAIL_PANES`
panes whose inferred agent is in the fixed list: one guarded visible-screen
capture (no history, no `-e`, §10.7), at most `COCKPIT_TAIL_BYTES` read, of
which only the last `COCKPIT_TAIL_LINES` non-empty lines are matched. The bytes
are matched against fixed rules in memory and dropped. Only
`{rule_id, observed_at}` is kept. Each observation replaces the previous one; a
pane with no match in its latest observation has no inferred wait. History
before the visible screen is never matched.

---

## 9. Browser HTTP and WebSocket (#121)

### 9.1 Listener, origin and connection limits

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
- Limits (constants in §15; when reached, the new connection is closed at once
  and the existing ones are unaffected):

| Limit | Behaviour |
| --- | --- |
| `COCKPIT_CONNECTIONS` open TCP connections | Further accepts closed |
| `COCKPIT_PREAUTH_CONNECTIONS` connections not yet authenticated (HTTP without a valid token, WS before the auth message) | Further unauthenticated connections closed; authenticated ones are counted separately, so a session already open keeps working |
| `COCKPIT_HEADER_TIMEOUT` / `COCKPIT_HEADER_BYTES` | Request line and headers not complete in time or larger → connection closed, no response body |
| `COCKPIT_API_BODY_BYTES` | Larger body → `413`, connection closed |
| `WS_AUTH_TIMEOUT` | No auth message in time → WS closed |
| `COCKPIT_WS_MESSAGE_BYTES` | A WS message (fragments assembled) larger → WS closed with a fixed code; assembly stops at the limit |

### 9.2 Request rules

| Request | Rule |
| --- | --- |
| `GET /`, `GET /assets/*` | Host check only; returns no data |
| Every `/api/*` | POST only (others 405). `Origin` present and equal to the canonical origin. `Content-Type: application/json`. `X-Rrx-Build: <build-id>` present. `Sec-Fetch-Site`, if present, `same-origin`. Bodies `deny_unknown_fields` and ≤ `COCKPIT_API_BODY_BYTES` |
| WS `/ws/pane` | `Origin` equal to the canonical origin; subprotocol `rrx-cockpit.<build-id>`; first message `{type:"auth", token}` within `WS_AUTH_TIMEOUT` |

### 9.3 Sessions and launch-code hand-off

- `rrx cockpit open [--allow-input]` asks the cockpit (private socket) for a
  launch code: 256-bit, single use, `LAUNCH_CODE_TTL`, stored as a SHA-256
  digest with its input eligibility. The CLI builds the canonical URL with the
  code in the fragment, prints the URL, and opens it with `/usr/bin/open <url>`
  (argv only). The CLI then waits up to `LAUNCH_CODE_TTL` for the cockpit to
  report the exchange and prints the 6-character session label that the page
  shows in its header, so the operator can match the tab to the code.
- The page clears the fragment (`history.replaceState`) and calls
  `POST /api/session {code}`. Under the Authority lock, in one step: the digest
  is found, unused and not expired; it is marked used; a session with the code's
  input eligibility is created. A second exchange of the same code, concurrent
  or later, fails (T-AUTH). The response carries the view token (256-bit,
  `sessionStorage`, bearer), the session label and the browser-side limits
  (`COCKPIT_PENDING_INPUT_BYTES`, `COCKPIT_INPUT_FRAME_BYTES`) read from §15.
- Tokens are kept as SHA-256 digests in memory only, with `SESSION_ABSOLUTE` /
  `SESSION_IDLE` expiry. A cockpit restart invalidates all.
- `rrx cockpit sessions` lists labels, creation time and input eligibility;
  `rrx cockpit revoke (--session <label> | --all)` revokes (§9.5).
- The fragment is never sent in HTTP (P-C1). The code is visible for its short
  life in the argv of `/usr/bin/open` and to LaunchServices and Chrome history;
  same-UID processes can read it anyway, and another OS user who could read it
  would also have to exchange it before the operator's tab does. This is a
  residual (§17); the defences are single use, the short TTL and the label
  match.

### 9.4 Endpoints (closed list)

| Method | Path | Auth | Purpose |
| --- | --- | --- | --- |
| GET | `/`, `/assets/*` | none | Static app |
| POST | `/api/session` | launch code | Code → view token |
| POST | `/api/session/end` | view | Logout |
| POST | `/api/overview` | view | `{cursor?, focus_project?}` → one snapshot page (§6.3) from the in-memory snapshot (never a direct rrxd call) |
| POST | `/api/ghostty/discover` | view | Run the list script (§12) |
| POST | `/api/ghostty/focus` | view | `{target_token}` |
| WS | `/ws/pane` | first-message token | One pane: snapshot frames; grant, input, revoke messages |

### 9.5 Grants, commit point and revocation

All browser authority state lives in one `Authority` value behind one mutex:
sessions (label, digest, revoked), launch codes, connections (`connection_id`,
session, target identity, view epoch, current grant, in-flight delivery, last
delivery id, outbound frame slot), grants, pending invalidations and the
delivery ring. The mutex is held only for in-memory checks and state
transitions; it is never held across `.await`, subprocess spawn or I/O.

- A WS connection is bound to one `target_token` at open and gets a random
  `connection_id`.
- `{type:"grant_request", target_token}` is accepted only if the session is
  input-eligible, the message follows a click in the confirmation dialog showing
  the exact identity, the connection's latest snapshot frame matches the
  identity and is no older than `COCKPIT_INPUT_FRAME_MAX_AGE`, **and no delivery
  is in flight on the connection** (else `busy`). A grant is
  `{grant_id (random), session, connection_id, identity, created_at, expires_at}`
  with `GRANT_IDLE` / `GRANT_ABSOLUTE`. A new grant on the same connection
  replaces the old one; the old `grant_id` is dead.
- Input message: `{type:"input", grant_id, delivery_id, seen_frame_id, bytes}`;
  `delivery_id` is a `u64` that MUST be greater than the connection's last one
  (so only one number is kept per connection).

```text
deliver(msg):
lock Authority
  session live ∧ not expired (monotonic); connection open ∧ connection.session == session
  grant = connection.grant; grant.id == msg.grant_id; grant live ∧ not expired
  frame(seen_frame_id) on this connection; frame.identity == grant.identity; age ≤ max
  no in-flight delivery on this connection (else `busy`, not queued)
  msg.delivery_id > connection.last_delivery_id (else `replayed`)
  ── commit point: record R = {delivery_id, grant_id, state: started};
     connection.in_flight = R; connection.last_delivery_id = delivery_id
unlock
run guarded send-keys (§10.6), killed at TMUX_COMMAND_TIMEOUT  ── outside the lock
lock Authority
  R.outcome = accepted_by_tmux | refused(target_stale) | unknown
  if R.outcome ≠ accepted_by_tmux ∧ connection.grant.id == R.grant_id: grant dead
  connection.in_flight = none
  for each pending invalidation waiting on R: remove R from its wait set
unlock; reply {delivery_id, outcome}

invalidate(targets):   // {type:"revoke"}, session revoke, revoke --all, logout,
                       // connection close, expiry, identity change, grant replacement
lock Authority
  mark the affected sessions / grants / connections dead (no later commit passes)
  W = in-flight records whose grant is affected
unlock
wait until every record in W has an outcome (each bounded by TMUX_COMMAND_TIMEOUT)
report completion with [{delivery_id, outcome} for R in W]
```

- **Contract.** A delivery is either committed before the invalidation's locked
  step (then it is in `W`, the invalidation reports completion only after its
  outcome, and the outcome is listed), or after it (then it is refused and
  nothing is spawned). After completion is reported, no tmux command carrying
  input of an affected grant is running or can start. `accepted_by_tmux` and
  `unknown` outcomes in `W` are listed separately; an `unknown` one may have
  reached the pane.
- The CLI `revoke` and the WS `revoked` reply are sent at completion. The
  browser disables input locally at the click, before completion.
- A delivery's completion changes only its own grant: the check
  `connection.grant.id == R.grant_id` keeps a later grant alive, and
  `grant_request` is refused while a delivery is in flight, so a later grant
  cannot be created before the earlier delivery has an outcome.
- `unknown` is final: the grant dies, nothing is retried, and the operator must
  view a fresh frame and grant again.
- The browser keeps typed bytes in tab memory only while a delivery is in
  flight, at most `COCKPIT_PENDING_INPUT_BYTES`; further keys are refused locally
  with a visible count. Pending bytes are tagged with the `grant_id` they were
  typed under and are sent only with that `grant_id`; on `revoked`,
  `target_stale`, `unknown`, `grant_replaced`, any grant change or close they
  are dropped and the dropped count is shown.
- Frame limit `COCKPIT_INPUT_FRAME_BYTES`; rate `COCKPIT_INPUT_FRAMES_PER_SECOND`
  per grant. Only `isTrusted` keyboard, paste and IME `compositionend` events are
  forwarded. Paste containing a newline needs an extra confirmation (bracketed
  paste is not reproduced, §17).
- If P-T7 fails for a version, input to that version is restricted to printable
  ASCII plus C0 controls and other bytes are refused with
  `input_bytes_unsupported` (§19.1).

**Frame forwarding.** A snapshot is captured outside the lock and tagged with
the connection's view epoch. Under the lock it is put into the connection's
single outbound slot (replacing an unsent older frame) only if the connection is
open, the session is live, the view epoch is unchanged and the frame identity
equals the connection's identity. The writer takes the slot under the lock,
re-checks the same predicate, and only then writes. Session revoke, logout and
close clear the slot and close the WS under the lock; at most one frame write
that had already started can complete, and the browser clears the view on
`revoked` or close and renders nothing after it.

---

## 10. tmux (#120)

### 10.1 Process rules

- Every invocation is `"<fixed tmux path>" -N -S <canonical socket> <template>`,
  spawned with `rrx-spawn-hygiene`, argv only, stdin `/dev/null`, cleared
  environment (`PATH=/usr/bin:/bin`, `LANG=en_US.UTF-8`; `TMUX`, `TMUX_PANE`,
  `TMUX_TMPDIR` never inherited), killed at `TMUX_COMMAND_TIMEOUT`. Stdout is
  read up to the template's cap (`COCKPIT_FRAME_BYTES`, `COCKPIT_TAIL_BYTES`,
  `COCKPIT_LIST_BYTES`); beyond the cap the child is killed and the result is
  `too_large` (snapshot, list) or no inference (tail).
- The builder is an enum of the templates in §10.7. Unrepresentable:
  `attach-session`, `-C`, `new-*`, `kill-*`, `respawn-*`, `split-window`,
  `pipe-pane`, `run-shell`, `set-option`, `set-hook`, `source-file`, `bind-key`,
  `switch-client`, `resize-*`, `refresh-client`, `load-buffer`, `set-buffer`,
  `paste-buffer`, `send-keys -K/-X/-R/-M`.
- The cockpit never signals a tmux server or pane process.

### 10.2 Listing and admission (Q7)

- **Filesystem-only listing** (no tmux I/O): the directory `tmux-<uid>` under
  the realpath of `/tmp` (owned by the UID, mode 0700, not a symlink). An entry
  is taken only if `lstat` shows a socket owned by the UID with link count 1 and
  a name matching `[A-Za-z0-9_.-]{1,64}`. Each such socket is listed by name with
  state `not_admitted` unless it has a current admission. Custom `TMUX_TMPDIR`
  and other directories are not supported.
- **Admission** (`rrx cockpit admit <socket-name>`, same-UID CLI over the
  cockpit socket):
  1. The name is a current listing entry; the cockpit records its `(dev, ino)`.
  2. The fixed tmux client's own version (`tmux -V`, no server contact) MUST be
     in `TMUX_PROVEN_VERSIONS`; otherwise `client_unsupported` and nothing is
     sent.
  3. The CLI prints a fixed warning — admitting lets the cockpit send tmux
     commands to this server; hooks and command aliases set on this server can
     run when it does; the cockpit does not inspect or block them; the B1 record
     for this version is in `doc/verification/issue-118.md` — and requires an
     interactive `y`.
  4. After `y`: `lstat` again (same `(dev, ino)`, owner, link count 1), then
     first contact `display-message -p <GENFMT>` reads `socket_path`, `pid`,
     `start_time`, `version`. The server MUST report exactly the canonical path
     of the entry (P-T4) and a `version` in `TMUX_PROVEN_VERSIONS`; otherwise
     `excluded_foreign` or `unsupported_version`, no admission is recorded, and
     nothing more is sent. This excludes unit-private sockets of rrx execution
     roots (`src/execution/resources.rs:280`, `src/execution/tools.rs:240–249`),
     which are not in the default directory anyway.
  5. The cockpit records `Admission { name, dev, ino, generation }` in memory
     (at most `COCKPIT_ADMISSIONS`) and the CLI prints the generation.
- **Before every later command** to that server: `lstat` MUST show the same
  `(dev, ino)`, owner and link count 1, and the command's guard contains the
  admitted generation (§10.6). A mismatch, or a guard reply `refused` for the
  generation, ends the admission (`not_admitted (expired)`); nothing more is
  sent until a new `admit`. `rrx cockpit unadmit <socket-name>` ends it at once.
  A cockpit restart ends every admission.
- The cockpit does not read or judge hooks or aliases on an admitted server.
  B1 (§18.3) measures and records whether the product argv can trigger them.

### 10.3 Version pin

`TMUX_PROVEN_VERSIONS` starts empty. Every guard includes
`#{==:#{version},<V>}`. A version is added only by the rule in §18.3 B4.

### 10.4 Identity and browser view

```text
TmuxServerGeneration = { socket_path (canonical), server_pid, server_start_time, version }
TmuxPaneIdentity     = { generation, session_id, window_id, pane_id, pane_pid }
```

The browser sees only an opaque **target token**: HMAC-SHA256 with a per-process
random key over the canonical identity. A token from another process,
generation or pane does not resolve. Overview entries and frames carry the
token and display strings (socket name, session and window names, pane title,
cwd) only; never the socket path, a pid or a tmux object id.

### 10.5 Output frames, sanitising and retention

- A pane view polls one guarded snapshot every `COCKPIT_VIEW_INTERVAL`
  (`COCKPIT_VIEW_HIDDEN_INTERVAL` when hidden), at most `COCKPIT_MAX_VIEWS`
  views per cockpit. Each browser frame is a whole-screen replacement
  `{frame_id, target_token, width, height, cursor, alternate_on, mode_on, cells}`;
  there is no incremental stream. At most one frame per view waits to be sent
  (§9.5).
- If the guard refuses, the result is not proven (§10.6) or the identity
  differs, the frame is not sent. The view clears, shows `target_stale`, and any
  grant on that connection is invalidated.
- Sanitising: only printable text, `\n` and CSI SGR (`ESC [ <digits;> m`) pass.
  Every other escape (OSC 8, OSC 52, titles, DA/DSR/CPR, mouse and paste mode
  switches) and every C0 except `\n` are removed. No link detection; nothing is
  clickable. Screen text is shown as tmux renders it (AC7 (c)).

| Place | Retention |
| --- | --- |
| Disk | Never: no log, cache, rrxd record or crash dump of screen content |
| Cockpit memory | Latest frame per open view (≤ `COCKPIT_FRAME_BYTES`); transient tail bytes (≤ `COCKPIT_TAIL_BYTES`) until the rule match |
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
  [generation-only templates: the first four terms; no -t]

TRUE = 'display-message -p "rrx <nonce> begin" ; <operation> ; display-message -p "rrx <nonce> end"'
```

- `<nonce>` is 128-bit hex per call.
- Result classes, from stdout and the exit status together:
  - `proven`: the first line equals `rrx <nonce> begin`, the last line equals
    `rrx <nonce> end`, nothing else on stdout matches either form, and the exit
    status is 0. Only then is a snapshot, list or tail used, or an input
    reported `accepted_by_tmux`.
  - `refused`: stdout is exactly `rrx <nonce> refused` and the exit status
    is 0.
  - `unknown`: anything else — begin without end, a non-zero exit status, a
    timeout or kill, a closed pipe. Input → `unknown` (never replayed); view →
    frame dropped and `target_stale`.
- Substituted values come only from the cockpit's parsed observations and MUST
  match `%[0-9]+`, `@[0-9]+`, `\$[0-9]+` (COND only), decimal, lowercase hex, or
  canonical path `[A-Za-z0-9_./-]+`; anything else refuses before argv is built.
  No `$`, quote, `;` or `#` from data appears in a string tmux parses as a
  command.
- Claims under proof: COND and TRUE run without interleaving of another
  client's command or pane exit/respawn (B2, P-T5); a failure of a later command
  in TRUE prevents the end line or makes the exit status non-zero (P-T13).
  **If not proven, input is disabled.** There is no fallback to a separate check
  followed by `send-keys`.

### 10.7 Templates (the complete set)

| Template (operation inside TRUE) | Guard | Purpose |
| --- | --- | --- |
| `display-message -p <GENFMT>` (no `if-shell`) | none (first contact, only at step 4 of an admission) | generation |
| `list-panes -a -F <PANEFMT>` | generation | discovery |
| (no operation) | pane identity | identity query |
| `display-message -t <pane> -p <SIZEFMT> ; capture-pane -p -e -M -t <pane>` | pane identity | snapshot; `-M` shows the mode screen when the pane is in a mode, as a Ghostty client sees it |
| `capture-pane -p -t <pane>` | pane identity | visible screen for inference (no `-S`/`-E`, so no history; no `-e`) |
| `send-keys -H -t <pane> <hex…>` | pane identity + input terms | input |

`GENFMT`, `PANEFMT` and `SIZEFMT` are compile-time constants in
`src/cockpit/tmux/template.rs`. `PANEFMT` includes `pane_current_command`,
`pane_current_path`, `pane_dead`, `pane_dead_status`, `pane_last_output_time`
and `session_created`.

---

## 11. Versions, compatibility and recovery

| Surface | Contract |
| --- | --- |
| rrxd protocol (#119) | `PROTOCOL_VERSION` 14 → 15; `REPLACEABLE_PROTOCOLS` gains 15 (`src/cli/transport.rs:9–12`). Live discovery is exact-match (`endpoint.rs:30–37`): a 15 cockpit/CLI against a live 14 rrxd gets `Discovery::Invalid` (cockpit banner `rrxd_unavailable`), and vice versa. A second publisher is refused by the exclusive `endpoint.lock` |
| rrxd protocol (#122) | 15 → 16 for `TerminalBindingList/Set/Clear`, same rules. If another Issue takes a protocol number first, each step takes the next free number |
| Upgrade | 1. Old binary: `rrx daemon stop`. 2. Require `RuntimeStopped`; on `RuntimeStopPending` do not replace. 3. `rrx daemon status` not running. 4. Replace. 5. Start with the new binary. A leftover old descriptor from a crash is replaced because its protocol is replaceable |
| Store schema (#122) | `SCHEMA_VERSION` 17 → 18 adds `terminal_bindings`, its partial unique index and `terminal_bindings_by_project`, additive, one transaction, following the existing migration and writer-guard registration (`register_writer_contract`, `src/state/mod.rs:195`). Every path reaches the same catalog: a new Store, 17 → 18, every older supported version through the existing chain to 18, and the compiled reference built by `validate_layout` (`src/state/managed_binding/schema.rs:257–275`), which installs the new table in its reference. A 17 binary refuses an 18 Store (`state/mod.rs:197–201`). Recovery: run the new binary or restore a pre-upgrade copy. No downgrade migration. #119–#121 change no schema |
| Cockpit CLI socket | Descriptor `{protocol: "cockpit-local.1", build_id}` in the cockpit state dir. The CLI refuses a different `build_id` with "restart `rrx cockpit serve`" |
| Browser assets | `X-Rrx-Build` and the WS subprotocol carry `build_id`; mismatch → `409 reload_required` |

## 12. Regular Ghostty terminals (#120)

### 12.1 Process generation (no Apple Event)

The cockpit finds Ghostty with libproc through `libc` (`proc_listallpids`,
`proc_pidpath`, `proc_pidinfo(PROC_PIDTBSDINFO)`; no subprocess). A candidate
is a process whose canonical executable path is `<bundle>/Contents/MacOS/ghostty`
for a bundle whose `Info.plist` (file read) has `CFBundleIdentifier`
`com.mitchellh.ghostty` and a `CFBundleShortVersionString` in
`GHOSTTY_PROVEN_VERSIONS` (starts empty). Exactly one candidate gives

```text
GhosttyGeneration = { pid, start_time (pbi_start), executable_path, version }
```

Zero → `not_running` (or `unsupported_version` if a Ghostty process of an
unproven version runs); more than one → `ambiguous_instances`. Nothing is sent.

### 12.2 Closed capability

Exactly two operations, `List` and `Focus(id)`, each one compile-time embedded
JavaScript-for-Automation file run as
`/usr/bin/osascript -l JavaScript <script-file> <pid> [<id>]`:

- Both scripts create the application object only from the numeric `pid`
  argument (`Application(<pid>)`); the script text contains no application name,
  bundle id or path. An Apple Event addressed to a process id cannot start an
  application; when the process has exited, the script fails with
  `process_gone` — this is a condition to prove (P-G6), not an assumption.
- `list.js` → `{id, title, working directory}` per terminal.
- `focus.js <pid> <id>` counts terminals whose id equals `<id>`. Exactly one →
  that terminal's dedicated focus verb. Zero → `stale`. More → `ambiguous`.
- Scripts never use a generic verb (`perform action`), `doShellScript`, the
  Objective-C bridge (`ObjC.`, `$.`), `input text`, `keystroke`, `do script`,
  `write`, `System Events` or Accessibility.
- `id` from `list` MUST match `[A-Za-z0-9-]{1,64}` before it is passed as argv.
  Titles and working directories are display data (`inferred`).

### 12.3 Identity, consent and checks

- `GhosttyTerminalIdentity = { generation, terminal_id }`.
- Every script run: read the generation (§12.1) immediately before; run the
  script with that pid; read the generation again immediately after. If either
  read differs from the expected generation, the result is discarded and
  reported `stale`. For `Focus`, the expected generation is the one in the
  identity; a different current generation → `stale` before any script runs.
- What the post-check cannot undo: a focus already performed on the same pid.
  Because the event is addressed by pid and the pid's start time is checked on
  both sides, a focus can only reach a process with that pid; pid reuse by a
  non-Ghostty process inside one script run is a residual (§17).
- The first Apple Event is sent only after the operator presses "Discover
  Ghostty terminals". Denied or not-determined consent → typed message pointing
  to System Settings → Privacy & Security → Automation. No `tccutil`, no retry
  loop, no UI-scripting fallback. Focus needs a view session and is limited to
  one per `GHOSTTY_FOCUS_MIN_INTERVAL`.
- Each Discover re-derives the WorktreeKey from each listed working directory
  (§8.2); a terminal whose working directory changed is reclassified (P-G7).

## 13. Closed command surfaces and CLI

`rrx cockpit serve | open [--allow-input] | sessions | revoke (--session <label> | --all) | admit <socket-name> | unadmit <socket-name> | bind <candidate> --project … [--goal …] [--issue …] | unbind <id> --expected <v>`.

No CLI command creates a grant. The CLI prints external strings with C0, DEL
and C1 characters escaped.

## 14. Dependencies

| Dependency | Use | Rule |
| --- | --- | --- |
| `hyper` (HTTP/1 server only) | Listener | Added in #121; `Cargo.lock` diff reviewed; no TLS, no HTTP/2 |
| `tokio-tungstenite` (existing, `handshake`) | WS upgrade | Unchanged version |
| `libc` (existing workspace dependency, `Cargo.toml:22`) | libproc calls (§12.1) | No new crate |
| xterm.js (vendored, no addons) | Pane view | Embedded file with its SHA-256 recorded in the PR |

## 15. Constants (each defined once; tests reference the names)

| Name | Start value | Defined in |
| --- | --- | --- |
| `COCKPIT_PAGE_MAXIMUM` | 32 | `src/runtime/control/cockpit.rs` |
| `READ_PAGE_BYTES` (reused) | 256 KiB | `src/state/runtime/read.rs:22` |
| `GOAL_TITLE_BYTES` (reused) | 512 | existing |
| `COCKPIT_KEY_BYTES` | 64 | `src/runtime/control/cockpit.rs` |
| `COCKPIT_PAGE_DECODE_BYTES` | 4 MiB | `src/state/runtime/cockpit.rs` |
| `COCKPIT_PROJECT_BODY_BYTES` / `COCKPIT_GOAL_BODY_BYTES` / `COCKPIT_TASK_BODY_BYTES` | 64 KiB / 4 MiB / 1 MiB | same |
| `COCKPIT_GOAL_TASKS` | 4096 | same; the literal in `scoped_tasks` (`goals.rs:321`) is replaced by this name with no behaviour change |
| `COCKPIT_PATH_BYTES` / `COCKPIT_NAME_BYTES` / `COCKPIT_BRANCH_BYTES` / `COCKPIT_PHASE_BYTES` / `COCKPIT_TITLE_BYTES` | 4096 / 256 / 255 / 128 / `GOAL_TITLE_BYTES` | same |
| `COCKPIT_ROOT_COMMITS` | 16 | same |
| `COCKPIT_DISCOVER_TIMEOUT` / `COCKPIT_REQUEST_TIMEOUT` / `COCKPIT_TIMEOUT_BACKOFF` | 2 s / 2 s / 30 s | `src/cockpit/limits.rs` |
| `COCKPIT_SWEEP_INTERVAL` / `COCKPIT_SWEEP_DEADLINE` / `COCKPIT_SWEEP_REQUESTS` / `COCKPIT_SWEEP_BYTES` | 1 s / 800 ms / 16 / 4 MiB | same |
| `COCKPIT_PROJECTS` / `COCKPIT_GOALS_PER_PROJECT` / `COCKPIT_CACHE_GOALS` / `COCKPIT_CACHE_TASKS` | 64 / 64 / 256 / 8192 | same |
| `COCKPIT_SNAPSHOT_BYTES` / `COCKPIT_OVERVIEW_PAGE_BYTES` / `COCKPIT_SCOPE_RESTARTS_UNSTABLE` | 32 MiB / 256 KiB / 3 | same |
| `TMUX_COMMAND_TIMEOUT` / `COCKPIT_OBSERVE_INTERVAL` / `COCKPIT_OBSERVATION_TTL` / `COCKPIT_ACTIVE_WINDOW` | 2 s / 5 s / 15 s / 60 s | same |
| `COCKPIT_ADMISSIONS` / `COCKPIT_LIST_BYTES` / `COCKPIT_FRAME_BYTES` / `COCKPIT_TAIL_BYTES` | 16 / 1 MiB / 1 MiB / 64 KiB | same |
| `COCKPIT_TAIL_PANES` / `COCKPIT_TAIL_LINES` | 16 / 15 | same |
| `COCKPIT_VIEW_INTERVAL` / `COCKPIT_VIEW_HIDDEN_INTERVAL` / `COCKPIT_MAX_VIEWS` | 300 ms / 2 s / 4 | same |
| `COCKPIT_INPUT_FRAME_MAX_AGE` / `COCKPIT_INPUT_FRAME_BYTES` / `COCKPIT_INPUT_FRAMES_PER_SECOND` / `COCKPIT_PENDING_INPUT_BYTES` | 3 s / 1024 / 32 / 4096 | same; the browser receives the byte limits from `/api/session` |
| `COCKPIT_CONNECTIONS` / `COCKPIT_PREAUTH_CONNECTIONS` / `COCKPIT_HEADER_TIMEOUT` / `COCKPIT_HEADER_BYTES` / `COCKPIT_WS_MESSAGE_BYTES` | 32 / 8 / 5 s / 16 KiB / 8 KiB | same |
| `COCKPIT_GIT_TIMEOUT` / `COCKPIT_GIT_PROBES_PER_POLL` | 2 s / 8 | same |
| `LAUNCH_CODE_TTL` / `SESSION_ABSOLUTE` / `SESSION_IDLE` / `WS_AUTH_TIMEOUT` | 30 s / 12 h / 30 min / 5 s | same |
| `GRANT_IDLE` / `GRANT_ABSOLUTE` / `CANDIDATE_CODE_TTL` / `GHOSTTY_FOCUS_MIN_INTERVAL` | 30 min / 2 h / 10 min / 1 s | same |
| `COCKPIT_API_BODY_BYTES` / `DELIVERY_RING` | 16 KiB / 1024 | same |
| `TMUX_PROVEN_VERSIONS` / `GHOSTTY_PROVEN_VERSIONS` | empty | same |

Values change only after P-T10 has been recorded, except the Q6 exception
(lowering a limit to meet P-T9, then re-running the conditions that use it).

---

## 16. Impact analysis

### 16.1 Changed or added

| Target | Change | Kind | Unit |
| --- | --- | --- | --- |
| `src/runtime/control.rs` `ControlAction`, `ControlResponse`, `UnavailableReason`, `handle_read` (`:755–827`) | 3 read actions/responses, `ReadScopeChanged`, `ReadKeyUnrepresentable`, explicit arms | Wire, additive under protocol 15 | #119 |
| `src/runtime/control/cockpit.rs` | New DTOs, `Shown`, `Withheld`, state types, `COCKPIT_PAGE_MAXIMUM`, `COCKPIT_KEY_BYTES` | Additive | #119 |
| `src/state/runtime/cockpit.rs`, `src/state/runtime/mod.rs` (`mod cockpit;`) | Three Store readers, status derivation, constants | Additive | #119 |
| `src/state/runtime/read.rs` `finish` (`:134`) | Visibility `fn` → `pub(super)`; behaviour unchanged. `task_facts` is not touched | Refactor | #119 |
| `src/state/runtime/goals.rs:321` | Literal 4096 → `COCKPIT_GOAL_TASKS` | Refactor, no behaviour change | #119 |
| `src/cli/transport.rs:9–12` | Protocol 15 (then 16) | Breaking for mixed versions, as every step | #119, #122 |
| `src/cockpit/` (new) | Sweep, tmux, admission, Ghostty, Git probe, server, authority, assets | New code | #118–#122 |
| `src/cli/` | `rrx cockpit …` subcommands | Additive CLI | #121, #122 |
| `src/state/` schema, migration, writer guard, `managed_binding/schema.rs` reference install | Schema 18, `terminal_bindings`, two indexes | DB schema | #122 |
| `src/runtime/control.rs` | `TerminalBindingList/Set/Clear` | Wire, protocol 16 | #122 |
| `Cargo.toml`, `Cargo.lock` | `hyper` | Supply chain | #121 |
| `scripts/test-outside.sh` (new) | Outside test entry | Test infrastructure | first of #118/#119 |
| `doc/design/master/architecture.md` | Cockpit process, read surface, bindings | Master design | each implementing unit |

### 16.2 Affected places and plan

| Place (grep) | Effect | Plan |
| --- | --- | --- |
| Consumers of `UnavailableReason` variants in `src/cli/` (one named use, `src/cli/project.rs:160`; rendering is serde-based) | New variants | No edit; older CLIs never receive them (discovery refuses) |
| `ControlAction` matches: `handle_read` `_ => return Ok(None)` (`control.rs:819`) | New actions must not fall through | Explicit arms; T-A-ROUTE asserts each new action answers from `handle_read` |
| `HumanIngress::check` (`control.rs:626–635`) | Applies to all requests | Unchanged; new actions pass it |
| Callers of `read::finish` | Visibility only | Re-run reader tests unchanged |
| Endpoint/transport tests iterating `PROTOCOL_VERSION` / `REPLACEABLE_PROTOCOLS` | Constant change | Re-run unchanged |
| `scoped_tasks` callers (`GoalTasks`, `AttentionQueue`, `GoalFacts`) | Constant extraction | Re-run their tests unchanged |
| `ProjectList`, `ProjectStatus`, `ProjectGoals`, `GoalTasks`, `TaskSessions`, `AttentionQueue`, `TaskFacts`, `SessionView`, `PipelineGoalStatus` | Not called by the cockpit | Unchanged; T-A-COMPAT |
| Existing CLI JSON of `ProjectState`/`GoalState`/`TaskState` | New DTOs embed them | Representation unchanged; T-A-WIRE, T-A-COMPAT |
| Layout validation (`validate_layout`, writer guards, migration chain) | Schema 18 | Reference install updated in the same change; T-SCHEMA18 on every path |
| R4.1 occupancy, admission, PhaseSupervisor, stop/shutdown | Must ignore bindings | Unchanged; T-RRXD |
| `src/execution/tools.rs`, `src/execution/resources.rs` (unit tmux sockets), `src/execution/ipc.rs` tool list | Unrelated sockets | Unchanged; outside the default directory, never admitted |
| issue-81 "No public listener" AC | rrxd only | Kept; T-BIND-NET |
| Environment `TMUX`, `TMUX_PANE`, `TMUX_TMPDIR`, `PATH`, `HOME`, `GIT_*` | Inherited by children | Never inherited by tmux/Git/osascript children (T-TMUX-ENV, T-GIT-ENV) |
| Constants and thresholds (§15) | Test fixtures sized from them | Fixtures are built from the constant names, never copied numbers |
| Socket path length | macOS `sun_path` 104 bytes | Outside tests put sockets under a short `mktemp -d` directory, or use a short `-L` name, and assert length < 104 |

### 16.3 Not affected

Native adapters, Workflow/Review/Approval engines, pipeline actions, Goal
acceptance and the Store writers other than bindings: the cockpit reaches them
only through the pure readers.

## 17. Residual limits and accepted risks

- Same-UID processes can already type into any tmux pane, read any socket, read
  launch codes and send rrxd requests. The design protects against wrong-target
  delivery from races and against browser-origin attackers, not against
  same-UID malware (Q8).
- Accepted (Q7): hooks and command aliases that the operator set on an admitted
  tmux server can run when the cockpit sends commands, including first contact,
  and can change at any time. The cockpit does not inspect or block them; B1
  records what the product argv can trigger, and `admit` shows the warning.
- A new server whose socket gets the same `(dev, ino)` as the admitted one (inode
  reuse) receives one guarded command before its generation guard refuses and
  the admission ends.
- Other OS users (Q8): they can reach the TCP port and occupy up to
  `COCKPIT_PREAUTH_CONNECTIONS` unauthenticated slots (the operator's
  authenticated session keeps working, but a new tab cannot connect while the
  slots are full); they may be able to observe the launch code during its
  `LAUNCH_CODE_TTL` through argv, LaunchServices or Chrome history, and would
  have to exchange it first. No stronger defence is built.
- PID reuse with an equal `start_time`, or `pane_pid` reuse inside the same pane
  id, is not excluded beyond the combined COND terms. For Ghostty, pid reuse by
  another process during one script run is not excluded beyond the before and
  after generation reads.
- `length(CAST(body AS BLOB))` is evaluated for at most `maximum + 1` rows per
  request; if T-A-WORK shows it reads overflow pages, the page reads per request
  are bounded by `maximum + 1` times the largest stored body, which rrxd writers
  (same UID) control.
- A sweep is not a snapshot across scopes; a row created behind a cursor appears
  one rotation later. Statuses are shown with their observed age, not refreshed
  on a promised period.
- `active` does not distinguish system waits (quota, capacity, resource,
  Workflow gates); those Tasks show `active` while rrxd records a working state,
  or `unknown` for the waiting states listed in §5.7 (Q9).
- After an rrxd timeout, if the Store lock stays held longer than
  `COCKPIT_TIMEOUT_BACKOFF`, the cockpit can leave one more stale rrxd handler
  permit per backoff period.
- Model, PR, the agent and activity of Ghostty terminals show `unavailable`.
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
| T-A-PURE-SRC | `src/state/runtime/cockpit.rs` and the three `handle_read` arms reference no process, Git, filesystem or canonicalisation API (fixed forbidden-token list: `std::process`, `tokio::process`, `Command`, `crate::git`, `std::fs`, `canonicalize`, `Runtime`); the reader functions take only `&Transaction` and request values | Mutation: add a `crate::git` call or a `canonicalize` in a reader |
| T-A-NORECONCILE | A deleted-root Project reads as stored `Registered` with its stored identity | Mutation: recompute `repository_identity` |
| T-A-PAGE | Projects (incl. runs of `Removed`), Goals and Tasks, `maximum` ∈ {1, 7, `COCKPIT_PAGE_MAXIMUM`}, with page byte cuts forced by near-limit rows, decode-budget cuts, and interleaved invalid rows (non-UUID key, upper-case UUID, key at `COCKPIT_KEY_BYTES`, text or real `version`): every valid row exactly once, ascending, invalid rows counted once, termination; a key over `COCKPIT_KEY_BYTES` → `ReadKeyUnrepresentable` for that scope only | Mutations: cursor = last scanned row; `>` → `>=`; consume the lookahead; stop the page at an invalid row |
| T-A-WORK | Three counters (§5.9). Adding 20,000 rows to other Projects/Goals, 20,000 audit rows, a 2 × cap Workflow record, open and closed managed operations, quota and readiness rows, 20,000 pipeline runs in other Goals, and runs whose `task_id` names a missing or foreign Task does not change the work of one page. A Goal with `2 × COCKPIT_GOAL_TASKS` Tasks is refused with `ReadProjectionTooLarge` at no more work than one with `COCKPIT_GOAL_TASKS + 1`. Fetched bodies and bytes stay within §5.9; page reads are recorded for a row with a 2 × cap body | Mutations: call `task_facts` or `workflow_wait` from the reader; move the inventory `LIMIT` outside the aggregate; add `NOT INDEXED` to a seek; select the body in the scan |
| T-A-SCOPE | Stale epoch or Goal version → `ReadScopeChanged`; unknown or foreign cursor key → `ReadCursorInvalid`; each writes nothing | Mutation: drop the version check |
| T-A-BOUND | A row with every field at its cap and every character at its worst-case JSON escape fits a page alone (serialised bytes measured); over-cap body → that row `Withheld(TooLarge)` and paging continues; one bad field withheld alone; a Task title of half `COCKPIT_TASK_BODY_BYTES` → title `Withheld(TooLarge)` and the page ≤ `READ_PAGE_BYTES`; Project body `root` ≠ `root` column → `Withheld(Invalid)`; identity JSON invalid, unsorted, too long or non-hex → `repository` withheld; body/index mismatch → `Withheld(Invalid)` | Mutations: remove a field cap; remove the per-kind cap; skip the `root` comparison |
| T-A-TYPES | A Task body with `"version": true`, a body with a duplicate `id` key, and an oversized `Removed` Project: the first two → `Withheld(Invalid)`; the Project is returned as `Withheld` and its Goals are never requested by the sweep | Mutation: read identity fields with `json_extract` + `typeof` |
| T-A-STATE | Golden table over every `GoalState` × accepted × pipeline × Goal run state (none, each state, mismatched) and every `TaskState` × Task run state (none, each state, mismatched project, mismatched goal, run for a non-pipeline Goal): status and reason equal §5.7. Changing quota, capacity, readiness, scheduler, managed-operation, audit or Workflow rows leaves every response byte-identical. A run whose `task_id` names no Task appears in no response | Mutations: map `Created` to `active`; accept a run without the scope comparison; read a quota row; let a Goal run `held` override Goal `WaitingHuman` order |
| T-A-PIPE | Pipeline `held` (the `b9.rs` fixture) → Task `waiting_for_human/pipeline_held`; a running run → `active` with phase = latest step kind and worktree/branch from the run columns (`location_source = pipeline_run`); a Goal-kind `held` run → header `pipeline_held`; an unresolved Task under a cancelled Goal is read and shows its status | Mutation: skip Tasks of terminal Goals; use the stored state for pipeline Tasks; take the first step instead of the latest |
| T-A-WIRE | One fully populated value of each new type serialises to a fixed JSON (new enums `snake_case`, embedded stored enums `SCREAMING_SNAKE_CASE`); `deny_unknown_fields` rejects an extra key | Mutation: add `rename_all = "snake_case"` to a stored enum |
| T-A-PRIVATE | Markers in every §5.8 item, and a Project with `max_tasks` set to a unique marker number, never appear in any response of a full sweep or any browser message; the JSON key paths of fully populated rows ⊆ an approved allowlist (widening fails, narrowing does not) | Mutations: serialise the raw `Project`; include `max_tasks` |
| T-A-ROUTE | Each new action is answered by `handle_read`, not by the `_` fallthrough | Mutation: remove one arm |
| T-A-COMPAT | Existing tests of the readers in §5.1, `Events` and the CLI read commands pass with no edits to those test files (`git diff --stat` empty for them) | — |
| T-A-PROTO | `PROTOCOL_VERSION` is the new value; `REPLACEABLE_PROTOCOLS` contains every lower one; a live old descriptor is refused by `discover` without changing its bytes; a leftover old descriptor is replaced; a second publisher is refused | — |
| T-A-SCHEMA | #119–#121: `SCHEMA_VERSION` unchanged, no migration in the diff | — |
| T-SWEEP | Fake transport: at most one open request at any time; one page per turn, round-robin; the focus Project's scopes are read while another Project has a Goal at `COCKPIT_GOAL_TASKS` Tasks and a scope that changes on every read; pages per rotation ≤ the §6.2 formula from constant names; held serialised bytes ≤ `COCKPIT_SNAPSHOT_BYTES` and overview pages ≤ `COCKPIT_OVERVIEW_PAGE_BYTES` at the caps; caps mark `truncated`; partial rows never published; a differing header ends the chain; publishing a Projects/Goals scope drops children of absent parents; identity change drops the cache; each §6.1 stage yields its label (discover timeout → `rrxd_unavailable`, request timeout → `rrxd_unreachable`); no connection during `COCKPIT_TIMEOUT_BACKOFF` | Mutations: publish partial rows; issue the next request before the reply; serve a scope to completion before others; keep children of a removed parent; label a discover timeout `rrxd_unreachable` |
| T-FRESH | A published Tasks scope whose Goal is later published with another version, or whose next read is refused, too large, unstable or truncated, or any transport error, shows `unknown` for its statuses until republished; observed ages are shown; a Goal's header from page 1 is used for the chain | Mutations: keep showing the old status after invalidation; take the header of the last page without comparing |
| T-HOST | Only `Host: 127.0.0.1:<port>`; `localhost:<port>`, missing, `127.0.0.1.evil`, other port, IPv6 → 421 with the fixed body | Mutation: accept `localhost` |
| T-ORIGIN | `/api/*` needs POST, exact Origin, JSON, `X-Rrx-Build`; missing/`null`/other origin, GET, form type, `Sec-Fetch-Site: cross-site` refused; WS wrong Origin or subprotocol refused | Mutation: skip the Origin check |
| T-AUTH | Launch codes single-use and expiring; 32 concurrent exchanges of one code → exactly one success, and its session has the code's input eligibility; token from a previous process refused; WS without auth in time closed; token in the query ignored | Mutation: mark the code used after creating the session in a second lock section |
| T-LIMITS | Unauthenticated connections beyond `COCKPIT_PREAUTH_CONNECTIONS` closed while an authenticated session keeps answering; slow headers closed at `COCKPIT_HEADER_TIMEOUT`; headers over `COCKPIT_HEADER_BYTES` closed; a fragmented WS message over `COCKPIT_WS_MESSAGE_BYTES` closed without assembling more; a `delivery_id` not greater than the last refused; a capture over `COCKPIT_FRAME_BYTES` → `too_large`, child killed; a non-reading WS client keeps at most one queued frame | Mutations: remove the preauth cap; queue frames without the single slot |
| T-NOCRED | No `Set-Cookie`, no CORS header on any response | — |
| T-PRIVATE-BROWSER | Distinct markers: an rrxd projection marker (T-A-PRIVATE), the view token and launch code (appear only in their carrying messages, never in overview, frames, errors or logs), and tmux identity values (socket path, pids, `%`/`@`/`$` ids never in any browser message; frames and overview key paths ⊆ allowlist) | Mutation: serialise `TmuxPaneIdentity` into a frame |
| T-RENDER | The embedded assets contain no `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write` or `eval`; titles, paths and names with HTML, ANSI and C0/C1 characters are printed by the CLI escaped | Mutation: render a title with `innerHTML` |
| T-SEP | View-only session: `grant_request` and input refused; eligible session without grant: input refused; no HTTP route reaches a binding write or an admission | — |
| T-NOAUTO | Discovery, view, reconnect, admission, bind and unbind never create a grant | — |
| T-COMMIT | Revoke before commit → refused, spawner count 0; with the fake spawner paused after commit and before spawn, `revoke` and `revoke --all` on two targets do not report completion until each paused delivery has an outcome, and the completion lists each `{delivery_id, outcome}` (including `unknown`); after completion, no spawn of an affected grant starts; expiry at the boundary uses the monotonic clock; non-increasing `delivery_id` refused; second frame in flight → `busy` | Mutations: report completion before waiting; move the commit record after the spawn |
| T-GRANT-RACE | Same connection: grant A, input with A, `grant_request` while A's delivery is in flight → `busy`; regrant B after A's outcome: every A frame after B is refused, B frames deliver; a forced `unknown` on an A delivery leaves B alive (guard on `grant_id`). Two connections on different targets: `revoke --all` concurrent with input on both: every delivery is refused with zero spawns or listed in the completion. 10,000 randomized interleavings with a fake spawner | Mutations: check `grant_id` outside the lock; per-target locks; kill the connection's current grant instead of the record's grant; allow `grant_request` during a delivery |
| T-FRAME-REVOKE | A snapshot captured before a session revoke and offered after it is never written; a frame captured before an identity change is never written | Mutation: skip the writer's re-check |
| T-UNKNOWN | Killing the tmux child after spawn → `unknown`, grant dead, spawner count stays 1 | — |
| T-TMUX-RESULT | Fake tmux outputs: begin+end+exit 0 → proven; begin only, begin+end with exit ≠ 0, a second begin line, refused with extra lines, timeout → `unknown`; exactly the refused line → `refused` | Mutation: accept on the begin line alone |
| T-STALE | Token for another pane, generation or key does not resolve; a frame from a changed identity is never sent | — |
| T-TMUX-CMDSET | The template enum emits only §10.7; full argv equality per template (not names only); every argv starts with `-N -S`; `if-shell` always has `-F`, the full conjunction, and begin/end lines; the snapshot has `-M` and `display-message -t` | Mutations: drop `-F`; drop one conjunct; drop the end line; add an argument |
| T-TMUX-GUARD | Every input argv contains all identity and input terms; data with `$`, `;`, `#`, quotes or spaces is refused before argv | Mutation: remove any one term |
| T-TMUX-ENV / T-GIT-ENV | Child environments contain only the fixed variables | — |
| T-SOCK | Symlinked dir, wrong mode or owner, symlink entry, hard-linked entry, invalid name → not listed; fake server reporting another `socket_path` at admission → `excluded_foreign`, no further command | — |
| T-ADMIT | Fake spawner: no command to any listed socket before `admit` + `y`; `admit` without `y` sends nothing; unproven client version → nothing sent; unproven server version → exactly one command (first contact), no admission; after admission, a changed `(dev, ino)`, owner or link count → admission expired and zero commands; a generation guard `refused` → expired and no further command; `unadmit` and restart → zero commands; the warning text is printed before `y` | Mutations: send first contact before `y`; skip the `lstat` re-check before a command |
| T-SANITIZE | OSC 8/52/0/2, DA/DSR/CPR, mouse and paste-mode switches, C0 removed; SGR kept; a URL is not a link | — |
| T-RETAIN | After a session with marker output, no file under cockpit state, rrxd state or logs contains the marker; error bodies contain no marker | — |
| T-INFER | Inferred waits come only from the latest visible-screen observation; a matched prompt that scrolled off or was answered clears on the next observation; inference is always labelled `inferred` | Mutation: keep the last match until TTL |
| T-ATTR | Two Projects and several worktrees: a pane in a worktree with one Task gets that Task's Goal/Phase/Issue at worktree level as `runtime`, never on the pane without a binding; a worktree with two Tasks → `ambiguous` listing both; a pipeline Task's run worktree is used; a cwd change reclassifies; same path with different root commits → `unregistered`; two matching Projects → `ambiguous`; moved worktree → binding `stale` | Mutation: take the first Task of several |
| T-BIND-CAS | Stale Project/Goal version, foreign Goal, mismatched identity, `Absent` with a Live binding, `Record{id, version}` whose row has another `target_key` or Project, `Record` against a cleared-and-recreated binding with an equal version, `Clear` with another `expected_target_key` → typed refusal, preimage unchanged; `TerminalBindingList` work for one Project does not grow with 20,000 bindings of other Projects | Mutations: compare version without id; skip the `target_key` comparison; list without the Project index |
| T-BIND-CONFIRM | A target, worktree, Project version or Goal version change between the printed confirmation and commit → `changed_while_confirming`, nothing sent | Mutation: skip the post-`y` re-check; leave versions out of the digest |
| T-RRXD | Bindings do not change admission, occupancy or Task scheduling | — |
| T-SCHEMA18 | A new Store, 17 → 18 and every older supported version → 18 give the same catalog as `validate_current_layout`'s reference; existing rows preserved; a 17 binary refuses an 18 Store; layout and writer-guard tests pass | Mutation: omit `terminal_bindings_by_project` from the reference install |
| T-GHOSTTY-CLOSED | Two enum variants; embedded scripts contain no forbidden verb or token and no application name, bundle id or path; the application object is built only from the pid argument; invalid id never reaches argv; the focus script checks the exact id count itself | Mutation: add a verb, a variant, or `Application("Ghostty")` |
| T-GHOSTTY-GEN | Fake libproc and fake osascript: generation changed before a focus → `stale`, no script run; changed between before and after → result discarded, `stale`; two qualified instances → `ambiguous_instances`, no script run; an unproven version → `unsupported_version`, no script run | Mutation: skip the after-read |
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
  `127.0.0.1` and tmux servers it started itself (Ghostty names also send Apple
  Events to the local Ghostty app, nothing else);
- start tmux servers only with `-f /dev/null` and either `-S <temp>/s` or, for
  `cockpit-accept`, `-L rrx-accept-<random>` in the default per-UID directory;
  admit only that server through the product CLI; kill and remove only the
  servers and sockets it started;
- use no heredoc, here-string or `$"…"`;
- create temporary directories with `mktemp -d "$TMPDIR/rrx-o.XXXXXX"`, keep
  socket paths under 104 bytes, and remove only what it created;
- write logs under `.rrx/test-outside/<name>/` and print the log path and a
  final `PASS`/`FAIL` per name.

| Name | Runs | Unit |
| --- | --- | --- |
| `rrxd-endpoint` | Endpoint and protocol tests that bind Unix sockets (T-A-PROTO) | #119 |
| `cockpit-tmux-qualify` | B1, B2, P-T1, P-T2, P-T5, P-T6, P-T13 on an isolated tmux server (`-S <temp>/s -f /dev/null`) | #118 |
| `cockpit-ghostty-qualify` | B3, P-G1–P-G7; needs the operator's GUI session and the operator's own Automation consent action | #118 |
| `cockpit-tmux-adapter` | P-T4, P-T7, P-T8, P-T9, P-T14 through the product adapter on an isolated server | #120 |
| `cockpit-serve` | Listener tests that bind `127.0.0.1` (T-HOST, T-ORIGIN, T-AUTH, T-LIMITS over a real socket, T-BIND-NET) | #121 |
| `cockpit-accept` | Product-path fixtures for #123: one tmux server `-L rrx-accept-<random> -f /dev/null` in the default per-UID directory, two temp repos registered as Projects in a temp rrxd state, cockpit serve; the operator admits the fixture server with `rrx cockpit admit`; other sockets in the directory are listed `not_admitted` and receive no command (I10, T-ADMIT); prints the canonical URL and stays up until interrupted or a fixed timeout | #123 |

Fixture panes record received bytes byte-exactly (raw terminal mode, a
recorder writing to a file in the temp directory). Only the harness creates and
kills its own servers; the product code never does.

### 18.3 Real-machine conditions (status of every item: **not run**)

All results go to `doc/verification/issue-<n>.md` with tool versions, tool
binary SHA-256, rrx source commit, harness hash and synthetic fixtures only.

| ID | Question / condition | Adopt if | Otherwise |
| --- | --- | --- | --- |
| B1 (measurement) | What can first contact or a guarded template trigger through hooks or `command-alias` on a server that has them? Isolated server with `command-alias` shadowing each template's command names to a marker-writing command, and `set-hook -g` and session/window/pane-scope hooks on every `after-*`, `command-error` and client hook. **Positive control first:** a non-product command known to trigger each trap writes its marker. Then run every product argv from `src/cockpit/tmux/template.rs` once, and repeat with a concurrent mutator toggling aliases and hooks during a loop of guarded commands | The run is valid when every positive control writes its marker. The per-argv marker counts are recorded either way | A missing positive marker → run invalid (fix the harness, rerun; never recorded as a result). Markers from product argv are recorded and cited by the `admit` warning; they do not stop any path (Q7) |
| B2 | Two fixture panes; cohorts with a concurrent mutator each: `respawn-pane`, `kill-pane`, `kill-server` + new server at the same path, `synchronize-panes` toggle (window, pane), copy-mode enter, `select-pane -d`. Each cohort mixes deliveries whose identity matches and deliveries that must not match (10,000 deliveries per cohort, P-T5). Snapshot and tail isolation run separately: no frame or tail from a new generation or another pane under the old identity | In every cohort ≥ 1 matching delivery arrives byte-exactly at the target **and** zero bytes reach any non-matching pane or new generation; snapshot/tail isolation holds. A run that refuses everything fails | §19.1 branch B2 |
| B3 | Ghostty via the product scripts and generation checks: quit Ghostty and run list and focus (no process started); quit and relaunch at the boundary between the generation read and the script, by an injected pause in the test build; restart with the same version; a second copy of the bundle at another path (→ `ambiguous_instances`); two windows/tabs with synthetic titles: focus each by id and confirm the frontmost id (list output + screenshot); stale id; relaunch and check id reuse; consent prompt appears only after Discover | No Ghostty process started by any script; after a restart at the boundary the result is `stale` and no terminal of the new process is focused; exact terminal frontmost every time otherwise; stale → `stale` with no focus change; ids not reused | §19.1 branch B3 |
| B4 | Qualification route: the #118 and #120 harnesses are `#[cfg(test)]` `#[ignore]` tests that inject the measured version; they record tool binary hash, version string, rrx commit and harness hash. A version is added to `TMUX_PROVEN_VERSIONS` only in the change that records a valid B1 and passing B2, P-T1, P-T2, P-T4–P-T9, P-T13 (P-T14 decides only whether last activity is shown); to `GHOSTTY_PROVEN_VERSIONS` only with passing B3, P-G1–P-G7. A version with a P-T7 failure is added with the ASCII input restriction compiled in for it. Then #123 runs the product path of a build containing the version | Fixture route passes; product path passes (§18.4 and P-T10–P-T12, P-C1–P-C2, Ghostty no-launch and exact focus, two-Project delivery, reconnect, unauthorized/stale refusal); a release build contains no override (a unique marker string of the test-only override is absent from the release binary) | The version is not added, or is removed by the change that records the #123 failure; nothing is enabled by the fixture route alone |
| P-T1 | `tmux -N` with each template against an absent socket starts no server and fails typed | — | §19.1 P-T1 |
| P-T2 | `synchronize-panes` on at window level / pane level / both / via `pane_synchronized`: the guard refuses and no sibling receives a byte; off: only the target receives | — | Input disabled (§19.1 B2) |
| P-T3 | Withdrawn: the hook-eligibility gate was removed (Q7); B1 records hook and alias effects | — | — |
| P-T4 | `#{socket_path}` reports the bind path, including via hard link or symlink; a new server started at the same path changes the socket's `(dev, ino)` | — | Listing limited to link count 1; if `(dev, ino)` can stay equal, the generation guard is the only detection and the §17 inode-reuse residual applies to every restart: §19.1 P-T4 |
| P-T5 | = B2 stress | — | Input disabled |
| P-T6 | Pane ids not reused within a server lifetime (create/kill 10,000 panes) | — | §19.1 P-T6 |
| P-T7 | `send-keys -H` delivers bytes 0x00–0xFF exactly | — | ASCII-only input for that version (§9.5); P-T11 and §18.4 step 3 run with the restriction |
| P-T8 | Snapshot frames (`-M`, `display-message -t`) reproduce what a Ghostty client of the same server shows: normal, alternate screen, copy mode, and after resizing a non-active pane; the size belongs to the captured pane; pane text cannot forge the begin, end or refused line | — | View `approximate` (RC4 not met while approximate) |
| P-T9 | A `COCKPIT_INPUT_FRAME_BYTES` frame fits the client message limit | — | Lower the constant (Q6 exception), re-run P-T9 and B2 |
| P-T10 | Observation at the §15 intervals does not change `session_attached`, client lists, window size, or trigger `destroy-unattached`; a Ghostty tmux client keeps working with unchanged size | — | Not accepted |
| P-T11 | Two Projects (two temp repos, one pane each on one admitted server): input granted to A reaches only A byte-exactly; B stays empty; grouping correct | — | Not accepted |
| P-T12 | Close tab, kill Chrome, kill cockpit, reconnect: panes keep `pane_pid`; no byte replayed; a new grant (and after a cockpit restart, a new admission) is required | — | Not accepted |
| P-T13 | Partial failure inside TRUE: the target pane is killed, or the client is killed, between the begin line and the operation (by a concurrent mutator, 1,000 runs each), and a deliberately failing later command: the result is never `proven`; input is `unknown`; no byte is re-sent | — | Input disabled (§19.1 B2) |
| P-T14 | `#{pane_last_output_time}` is a decimal time that advances when the pane prints | — | Last activity `unavailable` for that version |
| P-G1–P-G4 | Pinned Ghostty exposes list and an exact focus verb by stable id through a pid-addressed application object; ids not reused after relaunch; denied/not-determined consent detectable without prompting outside Discover; focus brings exactly the chosen terminal forward | — | §19.1 B3 |
| P-G5 | Measure the quit/relaunch window between the generation read and the script within B3 | — | Any observed launch or focus of a new process fails B3 |
| P-G6 | A pid-addressed script against an exited Ghostty process fails `process_gone` and starts no process (process list before and after, 1,000 runs) | — | §19.1 B3 |
| P-G7 | The working directory that `list.js` reports follows a `cd` in the terminal's shell, and the cockpit reclassifies the terminal on the next Discover | — | Ghostty grouping only through bindings; RC1 (Ghostty grouping) not met: §19.1 B3 |
| P-C1 | Chrome sends `Origin` on same-origin POST and WS to `127.0.0.1`; the fragment never appears in requests or logs; `sessionStorage` is port-scoped; a synthetic code opened through `/usr/bin/open` is exchanged once and a second exchange fails | — | Not accepted |
| P-C2 | A page on another local port cannot `fetch`/WS the cockpit | — | Not accepted |

A condition not run is reported as **not proven**, never as passed.

### 18.4 Headed Chrome verification (#123; product path)

Synthetic markers and the `cockpit-accept` fixtures only, screenshots for each:

1. Before admission: the fixture socket and any other socket in the directory
   are listed `not_admitted` by name only. `rrx cockpit admit <fixture>` prints
   the warning, `y` admits it and prints the generation.
2. `rrx cockpit open`: both Projects, worktrees, panes and source labels
   visible; the CLI prints the session label shown in the page header;
   `localhost:<port>` shows the static 421 page.
3. View pane A: frames update; typing does nothing; input control disabled.
4. `rrx cockpit open --allow-input`, grant, type a marker: it appears in A (and
   in a Ghostty `tmux attach` client of that fixture server), not in B.
5. Revoke: input disabled immediately; after the revoke reports completion the
   next key does not arrive.
6. Regrant on the same tab, then send a frame carrying the old grant id (DevTools):
   refused; the new grant's input arrives.
7. Two tabs on A and B with grants; `rrx cockpit revoke --all` while typing in
   both: the completion lists the deliveries in flight; no key arrives after
   completion in either pane.
8. Toggle `synchronize-panes` on from Ghostty: the next input is refused with
   `target_stale`; B receives nothing.
9. Kill and respawn pane A: the view shows `target_stale` and clears; no byte
   reaches the new process; no frame from the new process is shown.
10. Kill the fixture server and start a new one at the same name: the server
    shows `not_admitted (expired)`; nothing is sent until it is admitted again.
11. Cross-origin page on another port: fetch/WS refused.
12. Close the tab, reopen with a new launch code: the Ghostty session is
    uninterrupted; no grant exists.
13. Ghostty: Discover prompts only then; deny → typed message; allow → list;
    Focus brings the exact terminal forward; no input control; no Ghostty launch
    when it was quit; a `cd` in a terminal reclassifies it on the next Discover.
14. `rrx cockpit bind`: the binding appears as `operator_confirmed`; the browser
    has no bind or admit control.

### 18.5 Regression

`scripts/local-ci.sh` at each unit's final SHA, plus the reader, endpoint,
transport, control, layout and Project CLI tests of §16.2, recorded with
command, SHA, counts and outcome in `doc/verification/issue-<n>.md`.

---

## 19. Implementation units

### 19.1 #118 Real-machine pre-qualification

| Item | Content |
| --- | --- |
| Prerequisites | None. Independent of #119 |
| Files | `src/cockpit/mod.rs` (module, not wired to the CLI), `src/cockpit/limits.rs`, `src/cockpit/tmux/template.rs` (pure argv builder, grammars, result parser, §10.6–§10.7), `src/cockpit/ghostty/list.js`, `src/cockpit/ghostty/focus.js`, `src/cockpit/ghostty/scripts.rs` (`include_str!`), `src/cockpit/ghostty/process.rs` (libproc generation, §12.1), `src/cockpit/qualify.rs` (`#[cfg(test)]`, `#[ignore]` harness), `scripts/test-outside.sh` (`cockpit-tmux-qualify`, `cockpit-ghostty-qualify`), `doc/verification/issue-118.md` |
| In-process tests | T-TMUX-CMDSET, T-TMUX-GUARD, T-TMUX-RESULT, T-GHOSTTY-CLOSED, T-GHOSTTY-GEN (each with its mutation) |
| Real-machine | B1 (valid run recorded), B2 (incl. P-T2, P-T5), P-T1, P-T6, P-T13, B3 (incl. P-G1–P-G7), all through the product template and script modules, so the qualified argv is the product argv |

Branches when a condition is not met (no condition has been run yet):

| Result | Stop | Ask the operator |
| --- | --- | --- |
| A B1 positive control did not fire | Nothing beyond the run; the run is invalid and no version can be added until a valid B1 is recorded | — (fix the harness and rerun) |
| B1 valid, any product argv wrote a marker | Nothing stops (Q7). The record is cited by the `admit` warning | — |
| B2 / P-T5 / P-T2 / P-T13: any byte to a non-matching pane or new generation, a cohort with no matching delivery, or a `proven` result after a partial failure | Input path (#120 input, #121 grant/input). No fallback to check-then-send. The view continues only if the snapshot/tail isolation part passed. RC4, RC5 not met | Whether to redesign the input guard or defer the release |
| P-T1: `-N` started a server | All tmux I/O for that version | Whether another tmux version should be qualified |
| P-T4: a new server at the same path can keep `(dev, ino)` | Nothing stops; the inode-reuse residual (§17) is recorded as applying to every restart and shown in the `admit` warning | Whether that residual is acceptable for release |
| P-T6: pane id reused | Input path | Whether to redesign pane identity |
| B3 / P-G1–P-G7: launch observed, focus of a new process, wrong focus, id reuse, no exact verb, no pid-addressed object, cwd not followed, or prompt outside Discover | Ghostty part of #120 and #121 for that version. RC1 (Ghostty) and RC4 (Ghostty focus) not met | Whether another Ghostty version or a different focus mechanism should be designed |

The operator's answer is recorded in the Issue before any stopped work resumes.
A stopped path stays compiled-out of eligibility (empty proven list), never
"enabled with a warning". A view-only build after a B2 failure may proceed
through #121–#123 for the view part only; the release is not accepted (RC4, RC5).

### 19.2 #119 rrxd projection and client sweep

| Item | Content |
| --- | --- |
| Prerequisites | None |
| Files | `src/runtime/control.rs`, `src/runtime/control/cockpit.rs`, `src/state/runtime/cockpit.rs`, `src/state/runtime/mod.rs`, `src/state/runtime/read.rs` (`finish` visibility only), `src/state/runtime/goals.rs:321` (constant), `src/cli/transport.rs`, `src/cockpit/projection.rs`, `src/cockpit/limits.rs`, `scripts/test-outside.sh` (`rrxd-endpoint`), `doc/design/master/architecture.md`, `doc/verification/issue-119.md` |
| Tests | T-A-PURE, T-A-PURE-SRC, T-A-NORECONCILE, T-A-PAGE, T-A-WORK, T-A-SCOPE, T-A-BOUND, T-A-TYPES, T-A-STATE, T-A-PIPE, T-A-WIRE, T-A-PRIVATE, T-A-ROUTE, T-A-COMPAT, T-A-PROTO, T-A-SCHEMA, T-SWEEP, T-FRESH, with the §18.1 mutations |
| Real-machine | `rrxd-endpoint` through §18.2 only (Unix socket bind). No tmux, Ghostty or Chrome |

### 19.3 #120 tmux and Ghostty adapters

| Item | Content |
| --- | --- |
| Prerequisites | #118 merged with its recorded results. Only passing parts are made eligible; failing parts follow §19.1 |
| Files | `src/cockpit/tmux/{spawn,listing,admission,identity,guard,observe,snapshot,input}.rs`, `src/cockpit/sanitize.rs`, `src/cockpit/ghostty/{adapter,plist}.rs`, `src/cockpit/limits.rs` (proven versions), `scripts/test-outside.sh` (`cockpit-tmux-adapter`), `doc/verification/issue-120.md` |
| Tests | T-TMUX-ENV, T-SOCK, T-ADMIT, T-UNKNOWN, T-STALE, T-SANITIZE, T-INFER, T-GHOSTTY-CLOSED and T-GHOSTTY-GEN (adapter level), each with a fake spawner and its mutation |
| Real-machine | P-T4, P-T7, P-T8, P-T9, P-T14 via `cockpit-tmux-adapter`; then the B4 change adding the qualified versions. That change enables the versions for #123 on the product path; the release is not accepted until #123 passes, and a #123 failure removes the version |

### 19.4 #121 Loopback server and UI

| Item | Content |
| --- | --- |
| Prerequisites | #119 (snapshot), #120 (adapters; disabled paths still compile and show their typed state) |
| Files | `src/cockpit/server/{listener,http,ws,auth,authority}.rs`, `src/cockpit/local_socket.rs`, `src/cockpit/assets/` (app, vendored xterm.js), `src/cli/` (`serve`, `open`, `sessions`, `revoke`, `admit`, `unadmit`), `Cargo.toml`, `Cargo.lock`, `scripts/test-outside.sh` (`cockpit-serve`), `doc/design/master/architecture.md`, `doc/verification/issue-121.md` |
| Tests | T-HOST, T-ORIGIN, T-AUTH, T-LIMITS, T-NOCRED, T-PRIVATE-BROWSER, T-RENDER, T-SEP, T-NOAUTO, T-COMMIT, T-GRANT-RACE, T-FRAME-REVOKE, T-RETAIN, T-BIND-NET, with their mutations |
| Real-machine | `cockpit-serve`; P-C1 and P-C2 in headed Chrome against synthetic data |

### 19.5 #122 Association, state and bindings

| Item | Content |
| --- | --- |
| Prerequisites | #119, #120 (identities), #121 (cockpit CLI socket) |
| Files | `src/state/` schema 18, migration, layout reference and binding writer, `src/runtime/control.rs` (`TerminalBinding*`, protocol 16), `src/cli/transport.rs`, `src/cockpit/assoc/{worktree,matching,state}.rs`, `src/cli/` (`bind`, `unbind`), `doc/design/master/architecture.md`, `doc/verification/issue-122.md` |
| Tests | T-ATTR, T-BIND-CAS, T-BIND-CONFIRM, T-RRXD, T-SCHEMA18, T-GIT-ENV, T-INFER (state labels), protocol tests re-run for 16 |
| Real-machine | None. The Git probe tests create temporary repositories and run the fixed Git binary inside the sandbox through the ordinary entry `cargo test -p rrx --locked cockpit::assoc` (part of `scripts/local-ci.sh`), like the existing Git tests; they bind no socket and need no outside entry |

### 19.6 #123 Real-machine acceptance

| Item | Content |
| --- | --- |
| Prerequisites | #118–#122 merged; qualified versions present in the proven lists (B4) |
| Files | `scripts/test-outside.sh` (`cockpit-accept`), `doc/verification/issue-123.md` |
| Real-machine | P-T10, P-T11, P-T12, P-C1, P-C2, Ghostty no-launch and exact focus on the product path, §18.4 steps 1–14, release-binary override check |
| Not met | Any failure → release not accepted; record the failure; remove the affected version from the proven list if the failure is in a qualified path; the operator decides the next step. No exemption is written into RC1–RC6 |

---

## 20. Finding dispositions

### 20.1 Round 4 (Sol/high) and the operator decisions of 2026-11-27

"Exists?" was checked against the code at `063e38dee59e506d54fb925e304217e786b0b20f`
and the local tmux 3.8 manual by reading only; no SQLite, tmux, Ghostty or Chrome
was run for this round. The reviewer's SQLite measurement (VM steps 15 →
60,015) is cited as the reviewer's, not re-run.

| # | Finding | Exists? (evidence) | Closure | Test |
| --- | --- | --- | --- | --- |
| 1 High | First contact goes to a server before its eligibility is established; hooks have four scopes | Yes (design): the previous §10.2 allowed first contact on the client version and B1 alone, §17 said an unqualified server version receives one command; the tmux manual says hooks may be global or belong to a session, window or pane, while the previous check read only `-g` and the session | Operator admission per generation (Q7, §10.2): no command before `admit` + `y`; `lstat` and the generation guard before every later command; hooks and aliases of an admitted server are an accepted risk shown at admission; the hook-eligibility gate and P-T3 are withdrawn; B1 is a measurement (§18.3, §19.1) | T-ADMIT, T-SOCK, B1, P-T4, §18.4 steps 1 and 10 |
| 2 High | Revocation is ordered against the in-memory record, the spawn starts later | Yes (design): the previous §9.5 unlocked after recording `dispatched` and spawned afterwards, and invalidations reported at once | Revocation completes only after every in-flight delivery of the revoked grants has an outcome; completion lists them; after completion no input of those grants starts (§9.5 contract) | T-COMMIT (paused after commit, two targets), T-GRANT-RACE, §18.4 steps 5 and 7 |
| 3 Medium | Wait query scans `audit` and the Workflow body | Yes: `workflow_wait` counts `audit` by `json_extract` with no scope (`src/state/runtime/waiting.rs:249`) and walks `json_each` over the Workflow body (`waiting.rs:254`); `task_facts` calls it (`src/state/runtime/read.rs:1015`) | The cockpit readers no longer call `task_facts`, `observe` or `workflow_wait`; status comes from stored states and scope-equal runs only (§5.7, Q9) | T-A-WORK (audit, Workflow, managed-operation fixtures; mutation: call `workflow_wait`), T-A-STATE |
| 4 Medium | `pipeline_held` bound relies on a missing foreign key | Yes: `pipeline_runs` has a foreign key to `goals` only (`src/state/execution/pipeline.sql:47`), not to `tasks`; the claim checks Task scope in code (`src/state/execution/pipeline.rs:1178–1182`) | No Goal-wide run scan: one run probe per Task row by `pipeline_run_per_task` and one Goal run probe by `pipeline_run_per_goal`, each with scope comparison; mismatch → `unknown/pipeline_run_mismatch`; a run never looked up by a Task key is never read (§5.6–§5.7) | T-A-STATE (missing and foreign Task runs), T-A-WORK (20,000 runs elsewhere) |
| 5 Medium | Undecidable waits become `None` or a system wait | Yes: `observe` maps errors to `Held` (`waiting.rs:28`), `wait_fact` drops `Held` (`read.rs:1059`), `task_facts` maps a Workflow error to a Workflow wait (`read.rs:1015`) | Those functions are not called; status has five values with one reason; unclassified stored states and unreadable inputs are `unknown`; system waits are not read (§5.7) | T-A-STATE (quota/readiness/Workflow rows changed → identical responses) |
| 6 Medium | Old waits shown after a change was detected | Yes (design): the previous §6.3–§6.4 kept the published value until TTL and had no header rule | Invalidation on parent version change, refusal, failure and transport error; TTL removed; ages shown; header of page 1 adopted and compared (§6.3–§6.4) | T-FRESH, T-SWEEP |
| 7 Medium | Sweep cannot keep up at design scale; no byte bounds | Yes (design arithmetic in the finding; the previous caps allowed 1,024 Projects) | Small caps (`COCKPIT_PROJECTS` 64, Goal and Task caps), one page per turn round-robin, a focus lane, `COCKPIT_SNAPSHOT_BYTES`, `COCKPIT_OVERVIEW_PAGE_BYTES`, per-rotation page bound from constants, observed ages (§6.2–§6.4) | T-SWEEP |
| 8 Medium | Invalid keys and single large fields | Yes: primary keys are plain `TEXT` (`src/state/schema.sql:2`, `:8`, `:15`) and `version` has only `CHECK(version > 0)`; the `root` column (`schema.sql:3`) was not compared; the Task writer checks only a non-empty title (`src/state/mod.rs:1874–1877`) | Cursor carries the raw key (≤ `COCKPIT_KEY_BYTES`); invalid rows counted and consumed; over-long key → `ReadKeyUnrepresentable` for that scope; `root` compared; `COCKPIT_TITLE_BYTES`; worst-case escape fit (§5.2–§5.6) | T-A-PAGE, T-A-BOUND |
| 9 Medium | Purity test misses subprocesses; work test misses body bytes | Yes (design): T-A-PURE observed Store writes only; T-A-WORK counted VM steps only | T-A-PURE-SRC (structural, with mutation); readers take only `&Transaction`; three separate work counters incl. page reads; residual recorded if overflow pages are read (§5.9, §17) | T-A-PURE, T-A-PURE-SRC, T-A-WORK |
| 10 Medium | Secret boundary does not match browser data | Yes (design): AC7 forbade any token in browser messages while `/api/session` returns one; frames carried the internal identity | Three boundaries in AC7/I5; frames and overview carry an opaque token and display strings only; text-only rendering (§9.3, §10.4–§10.5) | T-PRIVATE-BROWSER, T-A-PRIVATE, T-RENDER |
| 11 Medium | Launch-code hand-off undefined | Yes (design gap). Not claimed that argv exposure happens | `/usr/bin/open` hand-off defined; code consumption and eligibility in one locked step; label match; exposure to other OS users documented as residual (Q8, §9.3, §17) | T-AUTH (concurrent exchange), P-C1 |
| 12 Medium | Old-grant completion vs re-grant; pending bytes; late frames | Yes (design ambiguity) | Completion kills only the record's grant; `grant_request` refused while a delivery is in flight; pending bytes tagged with their grant; single outbound slot with re-check before write (§9.5) | T-GRANT-RACE, T-FRAME-REVOKE |
| 13 Medium | No pre-auth and post-auth caps | Yes (design gap) | §9.1 limits table; increasing `delivery_id`; frame and tail stdout caps; one queued frame; pending-input cap; other-UID exhaustion of pre-auth slots is a residual (Q8, §17) | T-LIMITS |
| 14 Medium | What a tmux reply proves | Yes: the nonce line came first in TRUE; SIZEFMT had no `-t`; the manual documents `capture-pane -M` for the mode screen | Begin and end nonce lines plus exit status; three result classes; `display-message -t`; `capture-pane -M`; P-T8 extended; P-T13 for partial failure (§10.6–§10.7) | T-TMUX-RESULT, T-TMUX-CMDSET, P-T8, P-T13 |
| 15 Medium | Ghostty version and terminal id do not fix the process | Yes (design): the previous scripts addressed the application by bundle id after an `is running` check | Process generation by libproc; scripts address the pid only; generation read before and after every script; same-version restart and second bundle handled; boundary restart in B3; P-G6 for exited pids (§12) | T-GHOSTTY-GEN, T-GHOSTTY-CLOSED, B3, P-G5, P-G6 |
| 16 Medium | Sources cannot show Task, pipeline Phase, activity, Ghostty cwd | Yes: bindings have no Task; pipeline worktree and branch are `pipeline_runs` columns (`pipeline.sql:41`), the stage is the latest `pipeline_steps` row (`src/state/execution/pipeline/status.rs:120–122`); the tmux 3.8 manual lists `pane_last_output_time` and `session_created` and no `pane_activity` | Task/Phase of a terminal by binding Goal + location equality or `ambiguous`; pipeline phase and location from run and latest step; `pane_last_output_time` (P-T14); Ghostty cwd re-derivation (P-G7) (§5.6–§5.7, §8.1) | T-ATTR, T-A-PIPE, P-T14, P-G7, §18.4 step 13 |
| 17 Medium | Binding CAS does not fix the confirmed preimage; no list index | Yes: `HumanIngress::check` checks UID, instance, epoch and a non-nil request id only (`src/runtime/control.rs:626–635`); the previous schema had no Project index for bindings | Versions in the confirmation digest and the request; `target_key` and Project equality for `Record`; `expected_target_key` on Clear; same-UID direct requests stated; `terminal_bindings_by_project` (§7) | T-BIND-CAS, T-BIND-CONFIRM |
| 18 Medium | No #123 configuration reaching the product path without touching real sockets; stage conflicts | Yes (design) | Product discovery lists real sockets by name only; only the admitted fixture server (`-L rrx-accept-<random>`) gets commands; B4 enablement vs release acceptance separated; ASCII fallback and P-T9 lowering defined (Q6 exception, §18.2–§18.3, §19.1, §19.3) | `cockpit-accept`, T-ADMIT, B4 |
| 19 Low | Timeout labels and permits | Yes: `Discovery::Invalid` covers "timed out" (`src/cli/endpoint.rs:293–294`); the service holds a permit per connection (`src/cli/service.rs:191–197`) | Stage-based labels; `COCKPIT_TIMEOUT_BACKOFF`; permit residual stated (§6.1, §17) | T-SWEEP |
| 20 Low | Missing visibility and schema paths; Git test entry conflict | Yes: `finish` is a private `fn` (`src/state/runtime/read.rs:134`); stored enums use `SCREAMING_SNAKE_CASE` (`src/domain.rs:58–63`); `validate_layout` builds its own reference (`src/state/managed_binding/schema.rs:257–275`) | `finish` → `pub(super)`; enum representation fixed by T-A-WIRE; every schema path reaches the reference catalog; Git tests in the ordinary in-sandbox entry and the requirement wording aligned (§5.2, §11, §16, §19.5; requirements §7) | T-A-WIRE, T-SCHEMA18 |

Superseded round-3 closures: the freshness TTL (A3, A5) is replaced by §6.4; the
system-wait class and the `task_facts` reuse (A3, A7) are removed by Q9; the
hook-eligibility check (B Medium) is replaced by admission (Q7).

### 20.2 Round 3 (Sol/high)

| # | Finding | Exists in code? | Closure | Test |
| --- | --- | --- | --- | --- |
| A1 Medium | Cursor advanced past a `pack` cut skips Projects | Yes: `pack` returns a prefix (`src/state/runtime/read.rs:46–65`); the previous draft advanced to the last scanned id | Cursor = last final row; lookahead never consumed; zero-row pages advance only past final rows (§5.3 steps 8–9) | T-A-PAGE |
| A2 Medium | Per-poll SQL work unbounded | Yes: unbounded `count(*)` per Goal (`read.rs:596–600`); first Goal exempt from the Task budget (`read.rs:601`); correlated count in `PROJECT_GOALS_PAGE_SQL` (`read.rs:692`); `scoped_tasks` counts and sums before refusing (`goals.rs:318–323`); reads are synchronous under the Store lock (`src/runtime/control.rs:755–765`) | The cockpit no longer calls `AttentionQueue`, `ProjectGoals`, `GoalTasks`; own readers with the inventory `LIMIT` inside the aggregate and per-request bounds (§5.6, §5.9) | T-A-WORK |
| A3 Medium | Item cursor or stale observation can show "no wait" | Yes: `Item` is a position inside a Goal (`read.rs:579–623`); waits depend on Goal state and readiness/quota rows (`waiting.rs:10–16`, `:35–60`) | Status per Task row in the same transaction; no queue cursor (§5.7); freshness now §6.4 | T-A-STATE, T-FRESH |
| A4 Medium | Pipeline `held` and Tasks under terminal Goals lost | Yes: `held` → `WaitingHuman` with stored state unchanged (`src/state/execution/pipeline/tests/b9.rs:150–192`, `status.rs:211–214`); queue keeps terminal-Goal Tasks (`read.rs:851–853`) | Per-Task run state; Goal run; every Goal's Tasks read (§5.6–§5.7, §6.2) | T-A-PIPE |
| A5 Medium | Retry/cache rules do not guarantee freshness or bounds | Yes: Session writes do not bump the Task version (`src/state/execution/sessions.rs:4`, `:214`) | No `TaskSessions` read; only completed scopes published; now §6.2–§6.4 | T-SWEEP, T-FRESH |
| A6 Medium | Invalid stored values vs wire contract | Yes for the Project writer having no body bound (`src/state/mod.rs:500–513`; `schema.sql:5` only `json_valid`) | Identity fields read only by typed serde decode with column comparison; unreadable Projects `Withheld` and never traversed (§5.3, §5.4) | T-A-TYPES |
| A7 Medium | `max_tasks` and operations reach the cockpit | Yes: `ProjectLimitUnsupported { stored }` and operations (`read.rs:793–801`, `:877–878`) | No `AttentionQueue`; value-free reasons; key-path allowlist (§5.2, §5.8) | T-A-PRIVATE |
| A8 Low | Connection and failure classes differ from the API | Yes: `Hello` has no `request_id` (`src/cli/service.rs:204–207`); `Rejected` → generic error (`client.rs:27–30`); `Invalid` covers refusal and timeout (`endpoint.rs:293–294`) | §6.1 stage table | T-SWEEP |
| B High | Grant races missing from the stop conditions | Yes (design gap) | One authority lock; `grant_id` on every input; completion contract now §9.5 | T-GRANT-RACE, T-COMMIT, B2 |
| B Medium | First contact and qualification must be tied to the test path | Yes (design gap) | Positive controls in B1; product template module in the harness; B4 two stages; first contact now behind admission (§10.2) | B1, B4, T-ADMIT |
| B Low | Referenced design files absent from review material | Yes | This tracked design is the single source | — |

### 20.3 Rounds 1–2 (still closed)

| Topic | Section |
| --- | --- |
| Sync fan-out, delivery-time identity, generation and mode checks | §10.6, B2, P-T2 |
| No attach / control mode / server start; closed commands; Ghostty verbs | §10.1–§10.2, §10.7, §12.2, P-T1 |
| Commit point, per-connection grants, unknown is final | §9.5 |
| One canonical origin, POST APIs | §9.1–§9.2 |
| Pure bounded projection, field sources | §5, §8.1 |
| Human waits; repository identity matching | §5.7, §8.2–§8.3 |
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
