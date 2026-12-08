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
| D7 | Browser authority (view session, input grant) is cockpit-local and never becomes rrxd authority. One authority lock orders every check-and-commit against every invalidation; it is never held across subprocess I/O. A revocation completes only after the in-flight deliveries of the revoked grants have outcomes and any frame write of a revoked view has ended; completion promises that no new send or frame write of the revoked authority starts, not that tmux has finished executing an `unknown` delivery (§9.5) |
| D8 | Bindings are set and cleared only from the local CLI path, with compare-and-set on record id, version and target, and on the confirmed Project and Goal versions (§7) |
| D9 | Shipped proven lists for tmux and Ghostty start empty. A tmux entry is a qualified (client version, server version, limits digest) triple; a Ghostty entry is a version. An entry enters only with a recorded qualification (§18.3, B4) |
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

pub struct CockpitKey(String);   // stored primary-key text, 0..=COCKPIT_KEY_BYTES bytes (the empty key is
                                 // representable); opaque to the client. `after: None` = first page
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
pub enum CockpitPhase { Stored { name: String },
                        PipelineStep { kind: CockpitPipelineStep, state: CockpitPipelineStepState } }
pub enum CockpitPipelineStep { Prepare, Implement, Test, Review, Confirm, Fix, Release }
pub enum CockpitPipelineStepState {   // the CHECK set of `pipeline_steps.state` (pipeline.sql:103–104)
    Planned, Launching, Running, Exited, Committed, Adopted,
    Rejected, Limited, Interrupted, Unknown, Held, Abandoned,
}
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
   removal is soft; the empty key included); otherwise
   `Unavailable{ReadCursorInvalid}`.
4. **Scan.** Read at most `maximum + 1` **raw** rows (valid or not) in stored
   key order by keyset seek. The lower bound differs by page: the first page
   (`after: None`) has **no** key condition (`ORDER BY id` from the start of the
   scope), so a row with the empty key `''` is scanned; a continuation page
   uses `id > ?after`. Sizes are read only with `octet_length(c)` and stored
   text only with `CASE WHEN octet_length(c) <= ?cap THEN c END` (§5.4–§5.6);
   no form that converts or copies a value (`length(CAST(c AS BLOB))`,
   `substr`, `hex`, a bare `c` for a size) is used on a key, `root` or body. No
   body column is selected in the scan. A key longer than `COCKPIT_KEY_BYTES`
   (its `octet_length`; its text is not selected) ends the request with
   `Unavailable{ReadKeyUnrepresentable}` (the scope shows `refused`; rows of
   other scopes are unaffected).
5. **Raw positions.** Scanned rows 1..=`maximum` are the **candidates**; raw row
   `maximum + 1`, valid or not, is the **lookahead**. The lookahead is never
   consumed, counted or decoded on this page.
6. **Key check.** A candidate whose key does not parse as the typed id and
   re-format to the same text (the empty key never parses), or whose `version`
   is not an integer ≥ 1, is an **invalid row**: it is counted in
   `invalid_rows` exactly once (on the page that consumes it), it is not
   decoded, and it is consumed (the cursor may move past it, step 9) unless the
   page ended before it (steps 7 and 9); an unconsumed invalid row is neither
   counted nor passed and is met again by the next page.
7. **Decode plan.** Walk the candidates in raw order, skipping invalid rows. A
   row whose body size (with `root` for a Project) exceeds its per-kind cap is
   `Withheld(TooLarge)` and is not fetched. Otherwise it is admitted while the
   page's fetched bytes stay within `COCKPIT_PAGE_DECODE_BYTES`. Every per-kind
   cap is ≤ the budget, so the first valid candidate of a page is always
   admitted. The first valid candidate that does not fit ends this page; it and
   every later candidate are not consumed.
8. **Fetch and decode** admitted bodies by primary key with the existing
   `decode` (`src/state/mod.rs:2221`, serde into the stored type). The stored
   types are `deny_unknown_fields` (`src/domain.rs:152`, `:250`, `:300`).
   Decode failure, a duplicate key, a type mismatch, or a body identity field
   that differs from its column (`id`, `version`, and per kind: Project `root`;
   Goal `project_id`; Task `project_id`, `goal_id`, `issue`) →
   `Withheld(Invalid)` for the whole body. Fields are then checked against their
   caps (§5.4–§5.6); one failing field is withheld alone.
9. **Pack and finalise in one walk.** For each candidate in raw order up to the
   decode-plan stop: an invalid row or a filtered row (a decoded `Removed`
   Project) is final and the cursor moves to its key; a returned row (including
   a `Withheld` row) is added only if the serialised page still fits
   `READ_PAGE_BYTES` (`read.rs:22`), and then the cursor moves to its key. The
   first row that does not fit ends the page unconsumed.
10. `next = Some(cursor)` when the page ended before its last candidate (decode
   budget or byte fit), or when the lookahead row exists; otherwise `None`. The
   cursor key may be the empty key. A page can contain zero rows with `next`
   present (a run of invalid or `Removed` rows). If `next` would be required but no row was finalised, the
   reader MUST return `Unavailable{ReadProjectionTooLarge}` instead of a page
   without progress. Field caps are chosen so that one row with every field at
   its cap, every character at its worst-case JSON escape, fits
   `READ_PAGE_BYTES` alone (T-A-BOUND), so this guard is unreachable.

This replaces the existing `pack` helper (`read.rs:46–65`) for the cockpit
readers only, because `pack` returns a prefix and gives no "last final row".

### 5.4 `CockpitProjects`

- Scan: `SELECT CASE WHEN octet_length(id) <= ?K THEN id END, octet_length(id), typeof(version), version, octet_length(root), octet_length(body) FROM projects [WHERE id > ?1] ORDER BY id LIMIT ?2`
  (`?K = COCKPIT_KEY_BYTES`; the `WHERE` clause only on a continuation page,
  §5.3 step 4). Primary-key seek, no join. Neither `root` nor `body` text is
  selected in the scan. `octet_length(root) + octet_length(body)` is the row's
  size for the decode plan; `octet_length(root) > COCKPIT_PATH_BYTES` →
  `Withheld(TooLarge)`, nothing fetched.
- Fetch (admitted rows only, by primary key): `SELECT root, body FROM projects WHERE id = ?1 AND octet_length(root) <= ?P AND octet_length(body) <= ?B`
  (`?P = COCKPIT_PATH_BYTES`, `?B = COCKPIT_PROJECT_BODY_BYTES`); `root` is used
  for the body comparison of §5.3 step 8.
- SQLite version: `octet_length` exists from SQLite 3.43.0. The Store uses
  rusqlite 0.37 with the `bundled` feature (`Cargo.toml:17`), which compiles
  the SQLite shipped in `libsqlite3-sys` 0.35.0 (`Cargo.lock:434–435`). The
  bundled version is not asserted here; T-A-WORK asserts `sqlite_version()` ≥
  3.43.0 at test time, so a dependency change that drops `octet_length` fails
  a test instead of changing behaviour.
- Per-kind cap `COCKPIT_PROJECT_BODY_BYTES`. The Project writer has no body
  bound (`src/state/mod.rs:500–513`), so oversized rows exist in principle.
- A decoded `Removed` Project is filtered (§5.3 step 9). A `Withheld` Project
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
- Scan: `SELECT CASE WHEN octet_length(id) <= ?K THEN id END, octet_length(id), typeof(version), version, octet_length(body) FROM goals WHERE project_id = ?1 [AND id > ?2] ORDER BY id LIMIT ?3`
  over `goals_by_project (project_id, id)` (`src/state/read_indexes.sql:4`);
  `AND id > ?2` only on a continuation page (§5.3 step 4). The body is fetched
  by primary key for admitted rows only, with
  `AND octet_length(body) <= COCKPIT_GOAL_BODY_BYTES` in the fetch.
- Per-kind cap `COCKPIT_GOAL_BODY_BYTES`. Body decoded as `Goal`; `title`
  ≤ `GOAL_TITLE_BYTES`.
- Per returned row, the Goal status probes of §5.7: `goal_authority` (primary
  key), `goal_execution_profiles` (primary key `goal_id`,
  `src/state/execution/pipeline.sql:2–3`), and the Goal run (§5.6 step 5).
- No Task count is computed.

### 5.6 `CockpitTasks`

Steps, in this order, all inside the read transaction:

1. **Scope.** `SELECT version, octet_length(body) FROM goals WHERE id=?1 AND project_id=?2`;
   missing → the existing untyped refusal. Cursor checks (§5.3 step 3).
2. **Inventory bound, before anything else is read:**
   `SELECT count(*), max(octet_length(id)) FROM (SELECT id FROM tasks WHERE goal_id=?1 AND project_id=?2 LIMIT ?3)`
   with `?3 = COCKPIT_GOAL_TASKS + 1`. A count above `COCKPIT_GOAL_TASKS` →
   `Unavailable{ReadProjectionTooLarge}`; a maximum key size above
   `COCKPIT_KEY_BYTES` → `Unavailable{ReadKeyUnrepresentable}`. Both are decided
   before any key text is sorted or selected. The limit is inside the
   aggregate, so at most `COCKPIT_GOAL_TASKS + 1` index entries are visited.
   `tasks.goal_id` determines `project_id` through the foreign key to
   `goals(id, project_id)` (`src/state/schema.sql:14–25`).
3. **Goal header** (every page). If the Goal body is within
   `COCKPIT_GOAL_BODY_BYTES` and decodes with matching identity: `accepted`,
   `pipeline` and `status` by the probes and rules of §5.7. Otherwise
   `Unreadable`. The client compares headers across the pages of one chain
   (§6.3).
4. **Keys.** `SELECT id FROM tasks WHERE goal_id=?1 AND project_id=?2 [AND id>?3] ORDER BY id LIMIT ?4`
   (`?4 = maximum + 1`; `AND id>?3` only on a continuation page, §5.3 step 4).
   `tasks_by_goal` is not ordered by id (`schema.sql:25`), so this sorts keys
   only, at most `COCKPIT_GOAL_TASKS` entries of at most `COCKPIT_KEY_BYTES`
   each after step 2. No index is added. These keys are the raw rows of §5.3
   step 5 (the last one is the lookahead).
5. **Rows.** For the candidate keys only, by primary key:
   `typeof(version)`, `version`, `issue`, `octet_length(body)`; then
   §5.3 steps 6–9 with per-kind cap `COCKPIT_TASK_BODY_BYTES`. The decoded
   `Task` (`src/domain.rs:301–324`) MUST match `id`, `project_id`, `goal_id`,
   `version` and the `issue` column. Field caps: `title` ≤ `COCKPIT_TITLE_BYTES`,
   stored phase ≤ `COCKPIT_PHASE_BYTES`, paths ≤ `COCKPIT_PATH_BYTES`, branch
   ≤ `COCKPIT_BRANCH_BYTES`. The Task writer checks only that the title is
   non-empty (`src/state/mod.rs:1874–1877`), so a long title within the body
   cap exists in principle and is withheld alone.
6. **Pipeline probes** per decoded row, only for a pipeline Goal:
   - Run: `SELECT id, goal_id, project_id, state, CASE WHEN octet_length(worktree)<=?2 THEN worktree END, octet_length(worktree), CASE WHEN octet_length(branch)<=?3 THEN branch END, octet_length(branch) FROM pipeline_runs WHERE task_id=?1 AND kind='task'`
     over the partial unique index `pipeline_run_per_task`
     (`src/state/execution/pipeline.sql:49`): at most one index entry for the
     key. No body column. Scope equality is compared in Rust (§5.7).
   - Step (for **every** scope-equal run, whatever its state): `SELECT kind, state FROM pipeline_steps WHERE run_id=?1 ORDER BY seq DESC, attempt DESC LIMIT 1`
     over the primary key `(run_id, seq, attempt)` (`pipeline.sql:115`), the
     same ordering as the existing status reader
     (`src/state/execution/pipeline/status.rs:115–122`). `kind` and `state` are
     CHECK-constrained columns (`pipeline.sql:96`, `:103–104`); no body. A
     value outside the CHECK set → phase `Withheld(Invalid)`.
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
| 3 | Scope-equal Task run `held` | `waiting_for_human` | `pipeline_held` |
| 4 | Scope-equal Task run `completed` / `abandoned` | `stopped` | `pipeline_completed` / `pipeline_abandoned` |
| 5 | Scope-equal Task run `running`, and the Goal is not accepted | `unknown` | `goal_not_accepted` |
| 6 | Scope-equal Task run `running`, and the Goal state is not `Analyzing` / `Running` (e.g. `Paused`, which the existing lifecycle allows, `src/state/runtime/goals.rs:503–506`, and under which the scheduler selects no further step, `src/state/execution/pipeline/schedule.rs:187`) | `unknown` | `goal_not_running` |
| 7 | Scope-equal Task run `running` | `active` | `pipeline_running` |
| 8 | Task state `WaitingHuman` / `WaitingApproval` | `waiting_for_human` | `task_waiting_human` / `task_waiting_approval` |
| 9 | Task state `Failed` | `failed` | `task_failed` |
| 10 | Task state `Completed` / `Merged` / `Cancelled` | `stopped` | `task_completed` / `task_merged` / `task_cancelled` |
| 11 | Not accepted | `unknown` | `goal_not_accepted` |
| 12 | Goal state not `Analyzing` / `Running` | `unknown` | `goal_not_running` |
| 13 | Task state `Consulting` / `Planning` / `Implementing` / `Testing` / `Reviewing` / `Fixing` | `active` | `task_working` |
| 14 | Task state `Created` / `WaitingReview` / `WaitingQuota` / `WaitingCapacity` / `WaitingResource` / `ReadyForPr` / `PrCreated` | `unknown` | `task_state_not_classified` |

A Task with a scope-equal run never falls through to rows 8–14: the stored Task
state of a pipeline Task is not updated by the pipeline
(`src/state/execution/pipeline/tests/b9.rs:175–192`), so only rows 3–7 apply to
it. Rows 13–14 are one exhaustive `match` over `TaskState` with no wildcard
arm, so a new state does not compile until classified.

**Phase.** For a scope-equal run in any run state, the phase is the latest step
by `(seq DESC, attempt DESC)`: `CockpitPhase::PipelineStep { kind, state }`
(`Absent` if the run has no step). `kind` names the stage; whether the step is
executing is shown only from `state` (`running` / `launching` executing,
`planned` waiting to start — including a retry attempt not yet launched —,
`held` / `unknown` / `rejected` needing recovery, the others ended); the UI
never infers it from `kind` or from the run state. The worktree and branch of a
scope-equal run come from the run columns (`location_source = pipeline_run`,
`pipeline.sql:41`); otherwise phase, worktree and branch come from the Task
record. The pipeline run-state mapping repeats the existing one
(`src/state/execution/pipeline/status.rs:211–214`), except that `running` is
shown as `active` (only under an accepted Analyzing/Running Goal) with the step
instead of a stored Task state the pipeline does not update.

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

**Sizes without content.** Every size the readers decide on (key, `root`,
body, worktree, branch) is `octet_length(c)` on the column itself, and stored
text is selected only as `CASE WHEN octet_length(c) <= ?cap THEN c END`. This
form lets SQLite answer the size from the record header without loading an
overflowing value, while `length(CAST(c AS BLOB))` loads it first (the round 5
reviewer's SQLite opcode observation: `Column` with P5 = 0 then `Cast`, versus
P5 = 192 for `octet_length(c)`; cited, not re-run here). The contract is the
page counter, not the opcode: with every scanned body, `root` and worktree at
64 × its cap, the page reads of one page equal those with small values, and only
admitted bodies (≤ `COCKPIT_PAGE_DECODE_BYTES`) add pages (T-A-WORK).

**Keys.** Keys longer than `COCKPIT_KEY_BYTES` are refused by size without
selecting their text (§5.3 step 4, §5.6 step 2), and the Tasks key sort runs
only after every key in the Goal is known to be ≤ `COCKPIT_KEY_BYTES`. The
B-tree seek of a continuation page still compares the cursor key with stored
keys on its search path, and SQLite loads a compared key in full when it
overflows the page. Product writers store keys only from typed ids
(`id.to_string()`, e.g. `src/state/mod.rs:509–510`, `:1963–1965`,
`src/state/runtime/goals.rs:211–212`), so a long key exists only through a
same-UID process writing the Store directly; the seek cost with such keys is
the residual of §17, measured by T-A-WORK and bounded by the comparisons of one
seek, never by the number of scanned rows. Because each request is bounded, the
synchronous Store work that can continue after a client timeout is bounded by
the same table.

---

## 6. Client sweep (`src/cockpit/projection.rs`)

### 6.1 One request

Each rrxd request opens its own connection, strictly one at a time, so the
cockpit holds at most one open connection (`src/cli/service.rs:27`,
`:189–197`).

| Stage | Source | Result label |
| --- | --- | --- |
| `endpoint::discover` (descriptor, connect, `Hello`) under `COCKPIT_DISCOVER_TIMEOUT` → `Absent` (`src/cli/endpoint.rs:292`, `:301`) | No descriptor | banner `rrxd_absent`; every held scope is invalidated (§6.4) |
| `discover` → `Invalid` (malformed, mismatched, refused, timed out or another protocol, `endpoint.rs:293–294`), or `COCKPIT_DISCOVER_TIMEOUT` fires | Not distinguished | banner `rrxd_unavailable` ("start or restart `rrx serve` with this binary"); every held scope is invalidated (§6.4) |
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
- A published scope is **invalidated** at the moment any of these is
  **received** after its `observed_at`, whether or not the page that carries it
  is ever published:
  - a Goals page (any page of a Goals chain, published or partial) carries the
    scope's Goal with a version different from the Tasks scope's
    `goal_version`, or as `Withheld`; a Projects page carries the scope's
    Project as `Removed` or `Withheld` (this invalidates its Goals and Tasks
    scopes);
  - a partial page of the scope's own new chain carries one of its published
    rows with another version or as `Withheld` (that row is invalidated);
  - a later read of the scope itself ends with `ReadScopeChanged`,
    `ReadCursorInvalid`, `refused`, `too_large`, `unstable` or `truncated`, or
    returns a first page whose `goal_version` or header differs;
  - any rrxd request timeout or transport error, and any `discover` result
    other than `Valid` after an earlier `Valid` (`Absent`, `Invalid`, a
    malformed `Hello`, or `COCKPIT_DISCOVER_TIMEOUT`) (all scopes).

  An invalidated scope shows every status as `unknown`
  (`changed_since_observed` or `read_failed`). The invalidation is recorded
  with its time `invalidated_at` and is cleared **only** by publishing a chain
  of that scope whose first page was read after `invalidated_at` (and, for a
  Tasks scope, whose `goal_version` equals the latest Goal version received).
  A parent chain that stops before `next = None` (restart, truncation, refusal,
  sweep budget, rrxd failure) leaves the invalidation in place; adopting a Goal
  row or a Tasks header from an older chain never clears it. An identity change
  drops all scopes.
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
7. `rrx cockpit unbind <binding-id> --expected <version>` follows the same
   confirmation as steps 3–4. The cockpit reads the binding through
   `TerminalBindingList`, the Project and the binding's Goal (if any) through
   `CockpitProjects` / `CockpitGoals`, and re-observes the target (live
   identity or `gone`) and the WorktreeKey (or `unknown`). The CLI prints the
   binding `{id, version, target_key}`, the Project id and **version**, the
   Goal id and **version**, the observed target and WorktreeKey, and the digest
   of that text, then requires `y`. After `y`, immediately before commit, the
   cockpit repeats the reads; a different digest → `changed_while_confirming`,
   nothing sent. A stale binding whose target is `gone` both times can still be
   cleared, because `gone` is part of the confirmed text.
8. `TerminalBindingClear { request_id, instance, epoch, id, expected_version,
   expected_target_key, project, expected_project_version,
   goal: Option<{id, expected_version}> }` — the versions are those printed in
   step 7. rrxd refuses with the preimage unchanged (the record stays Live at
   its version) unless the row is Live at `expected_version` with
   `expected_target_key` and `project_id` = `project`; the Project is at
   `expected_project_version`; and the binding's Goal (if any) equals `goal.id`
   at `goal.expected_version` (`goal` is `None` exactly when the binding has no
   Goal). Then soft delete with a version bump.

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
delivery id, outbound frame slot, frame write in progress), grants, pending
invalidations, the delivery ring and the tmux admissions (§10.2). The mutex is
held only for in-memory checks and state transitions; it is never held across
`.await`, subprocess spawn or I/O.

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
  admission of the pane's server live (§10.2)
  ── commit point: record R = {connection_id, delivery_id, grant_id, state: started}
     (R is an object; it is never looked up again by delivery_id);
     connection.in_flight = R; connection.last_delivery_id = delivery_id
unlock
run guarded send-keys (§10.6), killed at TMUX_COMMAND_TIMEOUT  ── outside the lock
lock Authority
  if R.outcome is already set: ignore (a duplicate or late completion changes nothing)
  R.outcome = accepted_by_tmux | refused(target_stale) | unknown
  if R.outcome ≠ accepted_by_tmux ∧ R's connection is still open
     ∧ that connection's grant.id == R.grant_id: grant dead
  if R's connection.in_flight is R: in_flight = none
  for each pending invalidation waiting on R: remove R from its wait set
unlock; reply {delivery_id, outcome} on R's connection only (if still open)

invalidate(targets):   // {type:"revoke"}, session revoke, revoke --all, logout,
                       // connection close, expiry, identity change, grant replacement
lock Authority
  mark the affected sessions / grants / connections dead (no later commit passes)
  W = in-flight records whose grant is affected
  F = frame writes in progress on connections whose view is affected (frame forwarding)
  signal each write in F to abort
unlock
wait until every record in W has an outcome (each bounded by TMUX_COMMAND_TIMEOUT)
  and every write in F has ended (aborting does not wait for the peer)
report completion with [{connection_id, delivery_id, outcome} for R in W]
```

- **Contract.** A delivery is either committed before the invalidation's locked
  step (then it is in `W`, the invalidation reports completion only after its
  outcome, and the outcome is listed), or after it (then it is refused and
  nothing is spawned). Completion guarantees exactly two things: (1) **no new
  send** of an affected grant starts after the invalidation's locked step —
  every tmux client process that carried one has exited or been killed; and
  (2) every send that had started has a reported outcome, `accepted_by_tmux`,
  `refused` or `unknown`. It does **not** guarantee that tmux has finished with
  an `unknown` send: `unknown` means the client timed out, was killed or lost
  its pipe after the command may have been handed to the server, and tmux
  queues commands from a client (tmux manual, command queue) independently of
  the client's process. An `unknown` delivery may therefore still be executed
  by tmux after completion is reported — at most once, because it is never
  re-sent. Here, in the UI ("arrived", "may still arrive") and in §18.4, a
  delivery arrives when tmux runs its `send-keys` and takes the bytes for the
  pane, which the matching begin and end lines with exit status 0 show
  (§10.6). When tmux writes them
  to the pane's terminal and when the program in the pane reads them come later
  and are outside this contract: a full terminal or a slow reader can delay
  both past the completion for a delivery that arrived before it. The completion list and the UI show `unknown` deliveries separately
  as "may still arrive"; `accepted_by_tmux` ones as "arrived".
- Each completion entry carries the `connection_id`, so equal `delivery_id`s on
  two connections are attributed to their own connection. A late or duplicate
  completion of a record changes only that record (first outcome wins) and
  never a newer grant, a newer record with the same `delivery_id`, or another
  connection.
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
- If P-T7 fails for a proven entry and its restricted-set condition passes
  (§18.3 P-T7), input to that entry is restricted to the byte set
  `TMUX_RESTRICTED_INPUT_BYTES` (0x00–0x7E: C0 controls and printable ASCII,
  defined once in `src/cockpit/limits.rs`), checked in the cockpit before
  commit; a frame with any other byte is refused whole with
  `input_bytes_unsupported` and nothing is spawned (§19.1).

**Frame forwarding.** A snapshot is captured outside the lock and tagged with
the connection's view epoch. Under the lock it is put into the connection's
single outbound slot (replacing an unsent older frame) only if the connection is
open, the session is live, the view epoch is unchanged and the frame identity
equals the connection's identity.

The **frame boundary** is one point: the writer's locked step that re-checks
the same predicate, takes the slot and marks `frame write in progress` on the
connection. A frame whose locked step precedes an invalidation's locked step is
a pre-invalidation frame; any other frame is never written.

- After the locked step the writer writes the whole frame as one WS message
  outside the lock, racing an abort signal. An invalidation that finds the mark
  set (set `F` above) signals the abort; the writer then stops at once,
  whether it has not yet written a byte or is in the middle of a partial write,
  and the connection is closed without a close handshake. A WS message that is
  not complete is never delivered to the page (WebSocket messages are delivered
  whole), so a cut frame is never rendered.
- The writer clears the mark when the write completes or is aborted; the
  invalidation's completion (CLI `revoke`, WS `revoked`) waits for that (set
  `F`), so after completion no frame write of the revoked view is in progress
  and none can start.
- At most one pre-invalidation frame per connection can still arrive whole. The
  browser renders a frame only from a complete message received before
  `revoked` or the close; it clears the view on `revoked` or close and renders
  nothing after it.
- An identity change is the same: the view epoch is bumped under the lock and
  an in-progress write of the old identity is aborted.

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
  the realpath of `/tmp`. The **directory check** is: the realpath of `/tmp` is
  a directory owned by root with the sticky bit set (so no other non-root user
  can rename or remove `tmux-<uid>`), and `tmux-<uid>` is, by `lstat`, a
  directory (not a symlink) owned by the UID with mode exactly 0700 (so no
  other non-root user can create, rename or replace an entry in it). An entry
  is taken only if `lstat` shows a socket owned by the UID with link count 1 and
  a name matching `[A-Za-z0-9_.-]{1,64}`. Each such socket is listed by name with
  state `not_admitted` unless it has a current admission. Custom `TMUX_TMPDIR`
  and other directories are not supported.
- **Who can swap a socket.** Under the directory check, only a process of the
  same UID, or root, can replace a socket in `tmux-<uid>` between the cockpit's
  last `lstat` and the `connect` of the tmux client. The cockpit cannot close
  that window (the tmux client connects by path). This is the same-UID residual
  of Q8 and §17; it is not defended further.
- **Admission** (`rrx cockpit admit <socket-name>`, same-UID CLI over the
  cockpit socket):
  1. The name is a current listing entry; the cockpit records its `(dev, ino)`
     and the `(dev, ino)` of `tmux-<uid>`.
  2. The fixed tmux client's own version (`tmux -V`, no server contact) MUST be
     the client version of at least one `TMUX_PROVEN_VERSIONS` entry whose
     limits digest equals this build's (§10.3); otherwise
     `client_unsupported` and nothing is sent.
  3. The CLI prints a fixed warning — admitting lets the cockpit send tmux
     commands to this server, including one unguarded first query; hooks and
     command aliases set on this server can run when it does and can also
     change what the cockpit's guards, operations and replies mean (an alias or
     hook can make a guard pass or refuse, run another command, or print a
     reply that looks like the cockpit's); the cockpit does not inspect or
     block them; a same-UID process can replace the socket between the
     cockpit's check and the connection; the B1 record for this version is in
     `doc/verification/issue-118.md` — and requires an interactive `y`.
  4. After `y`: the directory check and `lstat` again (same `(dev, ino)` of the
     directory and the socket, owner, link count 1), then first contact
     `display-message -p <GENFMT>` reads `socket_path`, `pid`, `start_time`,
     `version`. The server MUST report exactly the canonical path of the entry
     (P-T4), and (client version, reported `version`, this build's limits
     digest) MUST be a `TMUX_PROVEN_VERSIONS` entry; otherwise
     `excluded_foreign` or `unsupported_version`, no admission is recorded, and
     nothing more is sent. This excludes unit-private sockets of rrx execution
     roots (`src/execution/resources.rs:280`, `src/execution/tools.rs:240–249`),
     which are not in the default directory anyway.
  5. The cockpit records `Admission { admission_id (random), name, dir_dev,
     dir_ino, dev, ino, generation, live }` in the Authority (at most
     `COCKPIT_ADMISSIONS`) and the CLI prints the generation.
- **Before every later command** to that server: the directory check and
  `lstat` MUST show the same directory and socket `(dev, ino)`, owner and link
  count 1 (filesystem reads, outside the lock). Then, **under the Authority
  lock, immediately before spawn**, the command commits: its admission is
  `live` and unchanged, and the command is recorded as in flight on that
  `admission_id`; otherwise nothing is spawned. The command's guard contains
  the admitted generation (§10.6). A mismatch, or a guard reply `refused` for
  the generation, ends the admission (`not_admitted (expired)`); nothing more
  is sent until a new `admit`. A cockpit restart ends every admission.
- **`rrx cockpit unadmit <socket-name>`** marks the admission dead under the
  lock (no later commit passes), then waits until every command in flight on
  that `admission_id` has ended (each bounded by `TMUX_COMMAND_TIMEOUT`; input
  deliveries report their outcomes as in §9.5), and only then reports
  completion. After completion no command prepared under the old admission
  starts, including one whose argv was built and whose `lstat` passed before
  `unadmit`.
- **First contact and the swap window.** Step 4's first query is the only
  unguarded command. If a same-UID process swaps the socket between step 4's
  `lstat` and the client's `connect`, that query reaches the substitute server,
  whose reply may then be recorded as the admitted generation; later commands
  are guarded against that generation. A swap between a later command's
  `lstat` and `connect` delivers a guarded command to the substitute server,
  whose own hooks or aliases decide what the guard does. Both are the
  same-UID residual of §17 (Q8); the directory check excludes every other
  non-root user.
- The cockpit does not read or judge hooks or aliases on an admitted server.
  B1 (§18.3) measures and records whether the product argv can trigger them.

### 10.3 Version pin

`TMUX_PROVEN_VERSIONS` starts empty. An entry is
`{ client: <tmux -V string>, server: <#{version} string>, restricted_input: bool, limits_digest }`:
the exact client and server version pair that was qualified, whether input is
restricted to `TMUX_RESTRICTED_INPUT_BYTES` (§9.5), and the SHA-256
of the canonical text of the qualification-relevant constants of this build
(`COCKPIT_INPUT_FRAME_BYTES`, `COCKPIT_INPUT_FRAMES_PER_SECOND`,
`COCKPIT_FRAME_BYTES`, `COCKPIT_LIST_BYTES`, `COCKPIT_TAIL_BYTES`,
`TMUX_COMMAND_TIMEOUT`, `TMUX_RESTRICTED_INPUT_BYTES`, and the entry's
restriction flag), computed by one function in `src/cockpit/limits.rs`. An entry
whose digest differs from the build's is never matched, so lowering a constant
disables the entry until it is re-qualified. Every guard includes
`#{==:#{version},<V>}` with the server version of the matched entry. An entry
is added only by the rule in §18.3 B4.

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
`/usr/bin/osascript -l JavaScript - <pid> [<id>]`, with the embedded script
written to its standard input:

- Both scripts create the application object only from the numeric `pid`
  argument (`Application(<pid>)`); the script text contains no application name,
  bundle id or path. An Apple Event addressed to a process id cannot start an
  application; when no application process has the pid (it exited, or a
  process that is not an application holds it), the script fails with a
  process-gone code (-2700 while addressing, or -600/-609 when the event finds
  no running application) and reports `process_gone`: no application receives
  an event. This is a condition to prove (P-G6), not an assumption; P-G6
  observes the `process_gone` reply and the screen, not which code occurred.
  A -2700 after addressing stays `script_error`.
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
  The post-check only reports; it is not what keeps a wrong focus from
  happening. What must keep it from happening is proven by P-G6, on the
  product script path: when the pid has exited, the script replies
  `process_gone` (no application receives an event) and nothing is started;
  when the pid
  belongs to a non-Ghostty process that is not an application (P-G6 uses
  `/bin/sleep`), the script fails with a process-gone code and no application
  receives an event: -2700 while addressing, or -600/-609 when the event finds
  no running application. P-G6 requires the script's own reply to be
  `process_gone`, so a refusal for any other reason does not pass; which of
  those codes occurred is not distinguished (a GUI
  application taking over the pid is not measured and stays the residual
  recorded in the #118 verification record); when it belongs to a new Ghostty generation
  whose terminals were created fresh, `focus.js` counts zero terminals with the
  old `terminal_id` and does nothing. If P-G6 does not show all three together
  with its positive control, the Ghostty focus path stops (§19.1 B3).
- A Ghostty `terminal_id` names a terminal surface, not a process generation.
  Ghostty 1.4.0 restores its windows after a relaunch when window state is
  saved, and a restored terminal keeps its id (measured, P-G4). The token
  therefore pairs the id with the generation, and the generation reads above,
  not id uniqueness, refuse a token from an earlier generation. A Ghostty that
  takes over the pid inside one script run and has restored the focused
  surface can have that surface brought forward; focus sends no input, and the
  surface is the one Ghostty itself restored under that id (§17).
- The first Apple Event is sent only after the operator presses "Discover
  Ghostty terminals". Denied or not-determined consent → typed message pointing
  to System Settings → Privacy & Security → Automation. No `tccutil`, no retry
  loop, no UI-scripting fallback. Every script outside Discover (Focus, and
  the List of a bind or unbind re-observation) runs only after a fresh
  non-interactive check that consent is granted; consent withdrawn between
  that check and the event can still prompt (the check and the event are
  not atomic). Focus needs a view session and is limited to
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
| `TMUX_PROVEN_VERSIONS` (entries `{client, server, restricted_input, limits_digest}`, §10.3) / `GHOSTTY_PROVEN_VERSIONS` | empty | same |
| `TMUX_RESTRICTED_INPUT_BYTES` | 0x00–0x7E | same; used only by entries with `restricted_input` (§9.5) |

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
  and can change at any time. They can also change what a guard, an operation
  or a reply means (make a guard pass or refuse, run another command, print a
  line that looks like a begin, end or refused line). The cockpit does not
  inspect or block them; B1 records what the product argv can trigger, and
  `admit` shows the warning.
- Accepted (Q8): the socket swap window. `tmux-<uid>` is a 0700 directory owned
  by the UID under the root-owned sticky `/tmp`, checked before every command
  (§10.2), so only a same-UID process or root can replace a socket in it. Such a
  process can swap the socket between the cockpit's last `lstat` and the tmux
  client's `connect`: at admission, the unguarded first query then reaches the
  substitute server and its reply can be recorded as the admitted generation;
  later, a guarded command reaches the substitute server, whose hooks and
  aliases decide what the guard does. Nothing in the cockpit closes this
  window; it is within the same-UID trust above.
- A new server whose socket gets the same `(dev, ino)` as the admitted one (inode
  reuse) receives one guarded command before its generation guard refuses and
  the admission ends.
- An `unknown` delivery may be executed by tmux after a revocation reports
  completion (§9.5): the command may already be queued in the server when the
  client is killed. It is executed at most once (never re-sent) and is listed as
  "may still arrive".
- Other OS users (Q8): they can reach the TCP port and occupy up to
  `COCKPIT_PREAUTH_CONNECTIONS` unauthenticated slots (the operator's
  authenticated session keeps working, but a new tab cannot connect while the
  slots are full); they may be able to observe the launch code during its
  `LAUNCH_CODE_TTL` through argv, LaunchServices or Chrome history, and would
  have to exchange it first. No stronger defence is built.
- PID reuse with an equal `start_time`, or `pane_pid` reuse inside the same pane
  id, is not excluded beyond the combined COND terms. For Ghostty, a process
  that takes over the pid inside one script run and also has a terminal with
  the focused `terminal_id` is not excluded beyond P-G6 and the before and after
  generation reads (§12.3). With window-state restoration such a terminal is
  the restored surface itself, so the second condition is the ordinary case;
  the takeover inside one script run is what remains unlikely. The script
  sends no input. Bringing the surface forward shows its content, and keys
  the operator types next go to the restored shell; the same id does not
  promise the same shell or working directory. A GUI application other than
  Ghostty that takes over the pid would receive the Apple Event itself and
  could show an Automation prompt outside Discover; this is not measured
  (#118 verification record).
- Long keys on a seek path: a continuation page's B-tree seek compares the
  cursor key with stored keys on its search path, and SQLite loads a compared
  key in full when it overflows. Product writers store only typed ids, so such
  keys come only from a same-UID process writing the Store directly; the cost is
  bounded by one seek's comparisons and recorded by T-A-WORK (§5.9). Bodies,
  `root`, worktree and branch sizes never add page reads before the decode
  budget admits a row.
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
- To a follow-up Issue (round 5 Medium 8): retention near `COCKPIT_SNAPSHOT_BYTES`
  (old published and new partial rows together) and a progress guarantee for
  the selected Project and for later overview pages while other scopes update.
- To a follow-up Issue (round 5 Low 1): finer `unknown` reasons that name known
  stored stages (e.g. `ReadyForPr`, `PrCreated`) apart from unreadable values.
- To a follow-up Issue (round 5 Low 3): a bound on the frame ids kept to check
  `seen_frame_id`, and on the number, time and output size of Discover JXA child
  processes.

---

## 18. Verification

### 18.1 In-process tests

Each property test has a negative control and a named mutation that MUST make it
fail. Results go to the PR as a table. Fixtures are sized from §15 names.

| ID | Property | Negative control / mutation |
| --- | --- | --- |
| T-A-PURE | 100 calls of each cockpit reader, on success and on every refusal, leave a fingerprint of every table in `sqlite_schema`, `total_changes()`, the audit count and the owner epoch unchanged | Control: `ProjectList` on a deleted-root Project changes the fingerprint. Mutation: call `reconcile_one` from `CockpitProjects` |
| T-A-PURE-SRC | Allowlist, not a forbidden-token list. A lexical scan of `src/state/runtime/cockpit.rs` collects every `use` tree (with `as` aliases resolved to their source path), every `::`-qualified path and every called name that is not defined in the file; each MUST be in an approved allowlist of pure items (`rusqlite` transaction, row and parameter items; `crate::state::decode`; `super::read::finish`; `super::goals::owner_current`; the wire types of `src/runtime/control/cockpit.rs`; domain types; `serde`/`serde_json` value items; `std` collections, string, integer and error items). Widening the allowlist fails the test; narrowing does not. `macro_rules!`, `include!`, `extern crate`, `#[path]` and `unsafe` in the file fail it. The three `handle_read` arms MUST contain only a call to a function of that file with `&tx` and the request values. The reader functions take only `&Transaction` and request values | Mutations: `use super::project_control::reconcile_one as settle;` and a call through `settle` in a local helper; a helper in another module that calls `crate::git` imported under an alias; a `canonicalize` call; an extra statement in a `handle_read` arm |
| T-A-NORECONCILE | A deleted-root Project reads as stored `Registered` with its stored identity | Mutation: recompute `repository_identity` |
| T-A-PAGE | Projects (incl. runs of `Removed`), Goals and Tasks, `maximum` ∈ {1, 7, `COCKPIT_PAGE_MAXIMUM`}, with page byte cuts forced by near-limit rows, decode-budget cuts, and interleaved invalid rows (the empty key `''`, non-UUID key, upper-case UUID, key at `COCKPIT_KEY_BYTES`, text or real `version`): every valid row exactly once, ascending, every invalid row counted in `invalid_rows` exactly once over the whole chain, termination; a key over `COCKPIT_KEY_BYTES` → `ReadKeyUnrepresentable` for that scope only. Fixed case per kind with `maximum = 1` and rows in key order `''` (empty key), a valid key with `version = 'x'`, a valid row, a valid row: page 1 consumes `''` (invalid 1, rows 0, `next` = `''`), page 2 consumes the bad version (invalid 1, rows 0), pages 3–4 return the valid rows once each in order, the last with `next = None`; the lookahead is the raw next row whether valid or invalid | Mutations: cursor = last scanned row; `>` → `>=`; first page with `id > ''`; consume the lookahead; pick the lookahead as the first row after `maximum` valid rows instead of the raw `maximum + 1`th; stop the page at an invalid row |
| T-A-WORK | Three counters (§5.9). Adding 20,000 rows to other Projects/Goals, 20,000 audit rows, a 2 × cap Workflow record, open and closed managed operations, quota and readiness rows, 20,000 pipeline runs in other Goals, and runs whose `task_id` names a missing or foreign Task does not change the work of one page. A Goal with `2 × COCKPIT_GOAL_TASKS` Tasks is refused with `ReadProjectionTooLarge` at no more work than one with `COCKPIT_GOAL_TASKS + 1`. Fetched bodies and bytes stay within §5.9. **Content-free sizes:** on a file-backed Store, every scanned row of a page given a body of 64 × its per-kind cap, a Project `root` of 64 × `COCKPIT_PATH_BYTES` and a run worktree and branch of 64 × their caps leaves the page-read counter of the lookahead and `Withheld(TooLarge)` decisions equal to the same page with small values (a constant, independent of the stored sizes); only admitted bodies add pages. A Goal holding one Task key of 64 × `COCKPIT_KEY_BYTES` is refused with `ReadKeyUnrepresentable` before the key sort, and its page reads are recorded. Keys of 64 × `COCKPIT_KEY_BYTES` in the Projects scan are refused without selecting their text; the page reads of continuation seeks with such keys are recorded as the §17 residual and MUST NOT grow with the number of scanned rows. `sqlite_version()` ≥ 3.43.0 is asserted | Mutations: call `task_facts` or `workflow_wait` from the reader; move the inventory `LIMIT` outside the aggregate; add `NOT INDEXED` to a seek; select the body in the scan; replace one `octet_length(c)` by `length(CAST(c AS BLOB))`; select `root` in the Projects scan; sort Task keys before the key-size check |
| T-A-SCOPE | Stale epoch or Goal version → `ReadScopeChanged`; unknown or foreign cursor key → `ReadCursorInvalid`; each writes nothing | Mutation: drop the version check |
| T-A-BOUND | A row with every field at its cap and every character at its worst-case JSON escape fits a page alone (serialised bytes measured); over-cap body → that row `Withheld(TooLarge)` and paging continues; one bad field withheld alone; a Task title of half `COCKPIT_TASK_BODY_BYTES` → title `Withheld(TooLarge)` and the page ≤ `READ_PAGE_BYTES`; Project body `root` ≠ `root` column → `Withheld(Invalid)`; identity JSON invalid, unsorted, too long or non-hex → `repository` withheld; body/index mismatch → `Withheld(Invalid)` | Mutations: remove a field cap; remove the per-kind cap; skip the `root` comparison |
| T-A-TYPES | A Task body with `"version": true`, a body with a duplicate `id` key, and an oversized `Removed` Project: the first two → `Withheld(Invalid)`; the Project is returned as `Withheld` and its Goals are never requested by the sweep | Mutation: read identity fields with `json_extract` + `typeof` |
| T-A-STATE | Golden table over every `GoalState` × accepted × pipeline × Goal run state (none, each state, mismatched) and every `TaskState` × Task run state (none, each state, mismatched project, mismatched goal, run for a non-pipeline Goal): status and reason equal §5.7. Changing quota, capacity, readiness, scheduler, managed-operation, audit or Workflow rows leaves every response byte-identical. A run whose `task_id` names no Task appears in no response | Mutations: map `Created` to `active`; accept a run without the scope comparison; read a quota row; let a Goal run `held` override Goal `WaitingHuman` order |
| T-A-PIPE | Driven through the existing lifecycle and pipeline functions, not by inserting rows: (a) pipeline `held` (the `b9.rs` fixture) → Task `waiting_for_human/pipeline_held` with phase `{kind, state}` of the held latest step (`held`, `unknown` or `rejected`); (b) a running run under a Running accepted Goal → `active/pipeline_running` with phase = latest step `{kind, state}` and worktree/branch from the run columns (`location_source = pipeline_run`); (c) the same Goal then paused through the existing Goal lifecycle (`GoalControl::Pause`, `src/state/runtime/goals.rs:503–506`) with the run left `running` → Task `unknown/goal_not_running`, Goal `stopped/goal_paused`, never `active`; (d) a step retried through the pipeline (a second `attempt` of the same `seq`, still `planned`) → phase = that attempt's `{kind, planned}`, not the earlier attempt's state; (e) a Goal-kind `held` run → header `pipeline_held`; (f) an unresolved Task under a cancelled Goal is read and shows its status | Mutations: skip Tasks of terminal Goals; use the stored state for pipeline Tasks; take the first step instead of the latest; order by `seq` only; evaluate `running` before the Goal state (Paused shows `active`); probe steps only for `running` runs; drop `state` from the phase |
| T-A-WIRE | One fully populated value of each new type serialises to a fixed JSON (new enums `snake_case`, embedded stored enums `SCREAMING_SNAKE_CASE`); `deny_unknown_fields` rejects an extra key | Mutation: add `rename_all = "snake_case"` to a stored enum |
| T-A-PRIVATE | Markers in every §5.8 item, and a Project with `max_tasks` set to a unique marker number, never appear in any response of a full sweep or any browser message; the JSON key paths of fully populated rows ⊆ an approved allowlist (widening fails, narrowing does not) | Mutations: serialise the raw `Project`; include `max_tasks` |
| T-A-ROUTE | Each new action is answered by `handle_read`, not by the `_` fallthrough | Mutation: remove one arm |
| T-A-COMPAT | Existing tests of the readers in §5.1, `Events` and the CLI read commands pass with no edits to those test files (`git diff --stat` empty for them) | — |
| T-A-PROTO | `PROTOCOL_VERSION` is the new value; `REPLACEABLE_PROTOCOLS` contains every lower one; a live old descriptor is refused by `discover` without changing its bytes; a leftover old descriptor is replaced; a second publisher is refused | — |
| T-A-SCHEMA | #119–#121: `SCHEMA_VERSION` unchanged, no migration in the diff | — |
| T-SWEEP | Fake transport: at most one open request at any time; one page per turn, round-robin; the focus Project's scopes are read while another Project has a Goal at `COCKPIT_GOAL_TASKS` Tasks and a scope that changes on every read; pages per rotation ≤ the §6.2 formula from constant names; held serialised bytes ≤ `COCKPIT_SNAPSHOT_BYTES` and overview pages ≤ `COCKPIT_OVERVIEW_PAGE_BYTES` at the caps; caps mark `truncated`; partial rows never published; a differing header ends the chain; publishing a Projects/Goals scope drops children of absent parents; identity change drops the cache; each §6.1 stage yields its label (discover timeout → `rrxd_unavailable`, request timeout → `rrxd_unreachable`); no connection during `COCKPIT_TIMEOUT_BACKOFF` | Mutations: publish partial rows; issue the next request before the reply; serve a scope to completion before others; keep children of a removed parent; label a discover timeout `rrxd_unreachable` |
| T-FRESH | A published Tasks scope whose Goal is later published with another version, or whose next read is refused, too large, unstable or truncated, or any transport error, shows `unknown` for its statuses until republished; observed ages are shown; a Goal's header from page 1 is used for the chain. **Gap cases:** (a) a Goals chain's page 1 (partial) carries the Goal with a new version, then the chain stops before `next = None` (restart, truncation, sweep budget, transport error): the Tasks scope is `unknown` from the moment page 1 is received and stays `unknown` through the stop and later turns; (b) after a successful read, `discover` returns `Absent`, then `Invalid` (a malformed `Hello`), then times out at `COCKPIT_DISCOVER_TIMEOUT`, each in a fresh run: every scope is `unknown` until republished; (c) after (a), adopting the old Goal row or an older chain's Tasks header does not clear the invalidation; only a chain started after it clears it | Mutations: keep showing the old status after invalidation; take the header of the last page without comparing; invalidate only when the Goals scope is published; clear the invalidation on adopting a Goal row; leave scopes valid on `Absent` or `Invalid` |
| T-HOST | Only `Host: 127.0.0.1:<port>`; `localhost:<port>`, missing, `127.0.0.1.evil`, other port, IPv6 → 421 with the fixed body | Mutation: accept `localhost` |
| T-ORIGIN | `/api/*` needs POST, exact Origin, JSON, `X-Rrx-Build`; missing/`null`/other origin, GET, form type, `Sec-Fetch-Site: cross-site` refused; WS wrong Origin or subprotocol refused | Mutation: skip the Origin check |
| T-AUTH | Launch codes single-use and expiring; 32 concurrent exchanges of one code → exactly one success, and its session has the code's input eligibility; token from a previous process refused; WS without auth in time closed; token in the query ignored | Mutation: mark the code used after creating the session in a second lock section |
| T-LIMITS | Unauthenticated connections beyond `COCKPIT_PREAUTH_CONNECTIONS` closed while an authenticated session keeps answering; slow headers closed at `COCKPIT_HEADER_TIMEOUT`; headers over `COCKPIT_HEADER_BYTES` closed; a fragmented WS message over `COCKPIT_WS_MESSAGE_BYTES` closed without assembling more; a `delivery_id` not greater than the last refused; a capture over `COCKPIT_FRAME_BYTES` → `too_large`, child killed; a non-reading WS client keeps at most one queued frame | Mutations: remove the preauth cap; queue frames without the single slot |
| T-NOCRED | No `Set-Cookie`, no CORS header on any response | — |
| T-PRIVATE-BROWSER | Distinct markers: an rrxd projection marker (T-A-PRIVATE), the view token and launch code (appear only in their carrying messages, never in overview, frames, errors or logs), and tmux identity values (socket path, pids, `%`/`@`/`$` ids never in any browser message; frames and overview key paths ⊆ allowlist) | Mutation: serialise `TmuxPaneIdentity` into a frame |
| T-RENDER | The embedded assets contain no `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write` or `eval`; titles, paths and names with HTML, ANSI and C0/C1 characters are printed by the CLI escaped | Mutation: render a title with `innerHTML` |
| T-SEP | View-only session: `grant_request` and input refused; eligible session without grant: input refused; no HTTP route reaches a binding write or an admission | — |
| T-NOAUTO | Discovery, view, reconnect, admission, bind and unbind never create a grant | — |
| T-COMMIT | Revoke before commit → refused, spawner count 0; with the fake spawner paused after commit and before spawn, `revoke` and `revoke --all` on two targets do not report completion until each paused delivery has an outcome, and the completion lists each `{connection_id, delivery_id, outcome}` (including `unknown`); after completion, no spawn of an affected grant starts; expiry at the boundary uses the monotonic clock; non-increasing `delivery_id` refused; second frame in flight → `busy`. **Handed-then-lost:** the fake tmux child reads the whole command (recorded as handed to the server) and then its pipe closes or it is killed at `TMUX_COMMAND_TIMEOUT`, on two targets during `revoke --all`: each such delivery is reported `unknown` in the completion and in the WS reply, the spawner count for it stays 1 (no re-send, before or after completion), and after completion every input frame of the revoked grants is refused with zero spawns | Mutations: report completion before waiting; move the commit record after the spawn; re-send an `unknown` delivery; report a handed-then-lost delivery as `accepted_by_tmux` |
| T-GRANT-RACE | Same connection: grant A, input with A, `grant_request` while A's delivery is in flight → `busy`; regrant B after A's outcome: every A frame after B is refused, B frames deliver; a forced `unknown` on an A delivery leaves B alive (guard on `grant_id`). Two connections on different targets: `revoke --all` concurrent with input on both: every delivery is refused with zero spawns or listed in the completion. **Attribution:** two connections each with an in-flight `delivery_id = 1` under `revoke --all` → two completion entries with distinct `connection_id`s, each with its own outcome. **Late completion:** connection X closes with its delivery `5` held in the fake spawner; connection Y (new grant B) then commits its own delivery `5`; X's delivery completes late with `unknown`, then again (duplicate): B stays live, Y's record `5` keeps its own state and outcome, the delivery ring has one entry per record, and nothing is sent on Y for X's outcome. 10,000 randomized interleavings with a fake spawner | Mutations: check `grant_id` outside the lock; per-target locks; kill the connection's current grant instead of the record's grant; allow `grant_request` during a delivery; look a completing record up by `delivery_id`; omit `connection_id` from completion entries; let a second completion overwrite the outcome |
| T-FRAME-REVOKE | Fake WS sink that can pause and accept part of a message. For each of a session revoke and a target identity change, at each of three points — (1) just after the writer's locked re-check, (2) just before the first write, (3) in the middle of a partial write — the invalidation aborts the write: the peer (a real WS client in `cockpit-serve`) receives no complete frame message after the boundary, the connection is closed, and the CLI completion is reported only after the writer cleared its mark. A frame whose locked re-check preceded the invalidation may arrive whole (at most one per connection) and is the only frame received. A snapshot captured before a session revoke and offered after it is never written; a frame captured before an identity change is never written | Mutations: skip the writer's re-check; do the re-check without setting the in-progress mark; report completion without waiting for the write to end; finish the partial write after the abort |
| T-UNKNOWN | Killing the tmux child after spawn → `unknown`, grant dead, spawner count stays 1 | — |
| T-TMUX-RESULT | Fake tmux outputs: begin+end+exit 0 → proven; begin only, begin+end with exit ≠ 0, a second begin line, refused with extra lines, timeout → `unknown`; exactly the refused line → `refused` | Mutation: accept on the begin line alone |
| T-STALE | Token for another pane, generation or key does not resolve; a frame from a changed identity is never sent | — |
| T-TMUX-CMDSET | The template enum emits only §10.7; full argv equality per template (not names only); every argv starts with `-N -S`; `if-shell` always has `-F`, the full conjunction, and begin/end lines; the snapshot has `-M` and `display-message -t` | Mutations: drop `-F`; drop one conjunct; drop the end line; add an argument |
| T-TMUX-GUARD | Every input argv contains all identity and input terms; data with `$`, `;`, `#`, quotes or spaces is refused before argv | Mutation: remove any one term |
| T-TMUX-ENV / T-GIT-ENV | Child environments contain only the fixed variables | — |
| T-SOCK | Symlinked dir, wrong mode or owner, symlink entry, hard-linked entry, invalid name → not listed; fake server reporting another `socket_path` at admission → `excluded_foreign`, no further command | — |
| T-ADMIT | Fake spawner: no command to any listed socket before `admit` + `y`; `admit` without `y` sends nothing; unproven client version → nothing sent; unproven (client, server, digest) entry → exactly one command (first contact), no admission; after admission, a changed socket or directory `(dev, ino)`, owner, link count, directory mode or `/tmp` sticky bit → admission expired and zero commands; a generation guard `refused` → expired and no further command; restart → zero commands; the warning text, including the hook/alias meaning sentence and the swap sentence, is printed before `y`. **`unadmit` completion:** a command whose argv is built and whose `lstat` passed, paused before its locked commit, then `unadmit` → zero spawns after `unadmit` returns; a command paused after commit and before spawn → `unadmit` does not report completion until it has ended; after completion, zero spawns on that `admission_id` | Mutations: send first contact before `y`; skip the `lstat` re-check before a command; skip the directory check; check the admission outside the lock or before `lstat`; report `unadmit` completion before in-flight commands end |
| T-PROVEN | Entry matching uses the exact (client, server) pair and the build's limits digest: a client of entry 1 with a server of entry 2 matches neither; changing any constant named in §10.3 changes the digest and no entry matches; an entry with `restricted_input` refuses a frame with a byte outside `TMUX_RESTRICTED_INPUT_BYTES` before commit with zero spawns and accepts a frame of only set bytes; every entry in the shipped list has a record in `doc/verification/` naming the same pair and digest (the test reads the record index) | Mutations: match client and server versions independently; leave a constant out of the digest |
| T-SANITIZE | OSC 8/52/0/2, DA/DSR/CPR, mouse and paste-mode switches, C0 removed; SGR kept; a URL is not a link | — |
| T-RETAIN | After a session with marker output, no file under cockpit state, rrxd state or logs contains the marker; error bodies contain no marker | — |
| T-INFER | Inferred waits come only from the latest visible-screen observation; a matched prompt that scrolled off or was answered clears on the next observation; inference is always labelled `inferred` | Mutation: keep the last match until TTL |
| T-ATTR | Two Projects and several worktrees: a pane in a worktree with one Task gets that Task's Goal/Phase/Issue at worktree level as `runtime`, never on the pane without a binding; a worktree with two Tasks → `ambiguous` listing both; a pipeline Task's run worktree is used; a cwd change reclassifies; same path with different root commits → `unregistered`; two matching Projects → `ambiguous`; moved worktree → binding `stale` | Mutation: take the first Task of several |
| T-BIND-CAS | Stale Project/Goal version, foreign Goal, mismatched identity, `Absent` with a Live binding, `Record{id, version}` whose row has another `target_key` or Project, `Record` against a cleared-and-recreated binding with an equal version → typed refusal, preimage unchanged. `Clear` with another `expected_target_key`, another Project, a Project version or Goal version other than the current one, a `goal` that is `None` for a binding with a Goal (or the reverse) → typed refusal, the record stays Live at its version; `TerminalBindingList` work for one Project does not grow with 20,000 bindings of other Projects | Mutations: compare version without id; skip the `target_key` comparison; list without the Project index; skip the Project or Goal version check on `Clear` |
| T-BIND-CONFIRM | For both `bind` and `unbind`: a target, worktree, Project version or Goal version change between the printed confirmation and commit → `changed_while_confirming`, nothing sent, the old record kept. `unbind` of a binding whose target is `gone` at both reads commits | Mutations: skip the post-`y` re-check; leave versions out of the digest; leave the observed target out of the `unbind` digest |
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
  the fixed tmux path, `/usr/bin/osascript` for Ghostty names, and
  `/usr/bin/caffeinate -d -i` around the cargo command for Ghostty names), with
  the four GitHub token variables unset before the entry runs any command, and
  removed again by `/usr/bin/env -u` for each cargo run;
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
| `cockpit-tmux-qualify` | B1, B2, P-T1, P-T2, P-T5, P-T6, the template part of P-T13 on an isolated tmux server (`-S <temp>/s -f /dev/null`) | #118 |
| `cockpit-ghostty-qualify` | B3, P-G1–P-G7; needs the operator's GUI session and the operator's own Automation consent action. Only these operator steps check the fixture before accepting `ready`, and otherwise name what is missing and ask again; every other step ends B3 on a wrong state as before. Each check asks only what the step then requires again: before P-G3, where no Apple Event may be sent, a single Ghostty process (libproc); both P-G7 `cd` steps, one List of the original generation with `rrx-118-a` in the given directory (compared as reported, as P-G7 records it) and, as a preparation condition only, `rrx-118-b` in `/tmp`; the P-G5 relaunch, a new generation at a new pid whose List shows both titles and every first-generation id restored; the P-G6 Ghostty-reuse step, the harness-launched replacement (same pid, new start time) whose List shows both titles and no old id. In P-G5 and the reuse step the generation found ready is the one measured, and P-G5 hands it to P-G4. Each List goes only to a generation the step already sends a List to; a List that fails is shown as a gap, and `stop` ends a step whose Ghostty is gone. A same-pid relaunch at P-G5, or a running Ghostty that is not the replacement at the reuse step, ends the case as not produced. A P-G5 case that ends without a result reports the step's own error | #118 |
| `cockpit-tmux-adapter` | P-T4, P-T7 (and its restricted-set condition), the adapter part of P-T8, P-T9, the handed-then-lost part of P-T13 (§18.3.1), P-T14 through the product adapter on an isolated server. Each record names the limits digest of the build it ran (§10.3); after a Q6 lowering, B2 and P-T9 are re-run at the commit with the lowered constant (`cockpit-tmux-qualify` for B2) and recorded with that digest | #120 |
| `cockpit-tmux-visual` | The visual part of P-T8: the operator attaches one read-only Ghostty tmux client to the isolated fixture server and answers, for the normal screen, the alternate screen, copy mode and the pane resized while not active, whether Ghostty shows the same pane as the product snapshot. Runs from the controlling terminal. P-T8 passes only with `P-T8-adapter` pass from `cockpit-tmux-adapter` and `P-T8-visual` pass (four `same` answers), both at the same commit and digest. The visual comparison covers text, colours, the edge marker and the size in all four modes, and the cursor in the three modes where the pane is active; the tmux client draws no cursor in an inactive pane, so its cursor position is outside P-T8. The Ghostty reference is identified by the version it reports (XTVERSION), which must have a passing B3 record; a `TMUX_PROVEN_VERSIONS` entry `{client, server, restricted_input, limits_digest}` (§10.3, B4 in §18.3) holds no Ghostty binary hash | #120 |
| `cockpit-serve` | Listener tests that bind `127.0.0.1` (T-HOST, T-ORIGIN, T-AUTH, T-LIMITS over a real socket, T-FRAME-REVOKE with a real WS client, T-BIND-NET) | #121 |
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
| B3 | Ghostty via the product scripts and generation checks: quit Ghostty and run list and focus (no process started); quit and relaunch at the boundary between the generation read and the script, by an injected pause in the test build; restart with the same version; a second copy of the bundle at another path (→ `ambiguous_instances`); two windows/tabs with synthetic titles: focus each by id and confirm the frontmost id (list output + screenshot); stale id; relaunch and record whether ids are kept by restored windows; consent prompt appears only after Discover | No Ghostty process started by any script; after a restart at the boundary the result is `stale` and no terminal of the new process is focused (the takeover of the same pid inside one script run with a restored terminal is the accepted exception of §17, not produced here); exact terminal frontmost every time otherwise; stale → `stale` with no focus change; id persistence across relaunch recorded | §19.1 branch B3 |
| B4 | Qualification route: the #118 and #120 harnesses are `#[cfg(test)]` `#[ignore]` tests that inject the measured version; they record tool binary hash, the client (`tmux -V`) and server (`#{version}`) version strings actually used, the limits digest of the build (§10.3), rrx commit and harness hash. An entry `{client, server, restricted_input, limits_digest}` is added to `TMUX_PROVEN_VERSIONS` only in the change that records, **for that exact client/server pair and that digest**, a valid B1 and passing B2, P-T1, P-T2, P-T4–P-T9, P-T13 (P-T14 decides only whether last activity is shown). Version-limited exception: for client `tmux 3.8` and server `3.8` only, the P-T2 `0:1` case that tmux 3.8 cannot produce is an owner-accepted residual (`issue-118.md`, 2026-11-29); it rests on the input guard requiring `#{pane_synchronized}` to be 0, P-T2 and B2 stay recorded as not proven and failed. The exception applies only while that unproduced case is the sole reason B2 fails; a produced `0:1` that is not refused, or any other failing B2 condition, blocks the entry. All other conditions, P-T13 included, must still pass for the same pair and digest, and no other version is covered. If P-T9 lowered a constant, the digest is that of the final constants, and B2 and P-T9 records with the old digest do not count. To `GHOSTTY_PROVEN_VERSIONS` only with passing B3, P-G1–P-G7. An entry with a P-T7 failure is added with `restricted_input = true` only if the P-T7 restricted-set condition passed. Then #123 runs the product path of a build containing the entry | Fixture route passes; product path passes (§18.4 and P-T10–P-T12, P-C1–P-C2, Ghostty no-launch and exact focus, two-Project delivery, reconnect, unauthorized/stale refusal); a release build contains no override (a unique marker string of the test-only override is absent from the release binary) | The version is not added, or is removed by the change that records the #123 failure; nothing is enabled by the fixture route alone |
| P-T1 | `tmux -N` with each template against an absent socket starts no server and fails typed | — | §19.1 P-T1 |
| P-T2 | `synchronize-panes` on at window level / pane level / both / via `pane_synchronized`: the guard refuses and no sibling receives a byte; off: only the target receives | — | Input disabled (§19.1 B2) |
| P-T3 | Withdrawn: the hook-eligibility gate was removed (Q7); B1 records hook and alias effects | — | — |
| P-T4 | `#{socket_path}` reports the bind path, including via hard link or symlink; a new server started at the same path changes the socket's `(dev, ino)` | — | Listing limited to link count 1; if `(dev, ino)` can stay equal, the generation guard is the only detection and the §17 inode-reuse residual applies to every restart: §19.1 P-T4 |
| P-T5 | = B2 stress | — | Input disabled |
| P-T6 | Pane ids not reused within a server lifetime (create/kill 10,000 panes) | — | §19.1 P-T6 |
| P-T7 | `send-keys -H` delivers bytes 0x00–0xFF exactly | — | Restricted-set condition, through the product input path on the fixture server (in #120 the adapter input entry `src/cockpit/tmux/input.rs` that the Authority calls, including the byte-set check; in #123 the browser input message → commit → guarded `send-keys`): every byte of `TMUX_RESTRICTED_INPUT_BYTES` delivered exactly (recorder), and every byte outside it refused with `input_bytes_unsupported` and zero spawns. If it passes: `restricted_input = true` for that entry (§9.5); P-T11 and §18.4 steps 4, 6 and 7 run with the restriction. If it fails: input disabled for that entry (§19.1) |
| P-T8 | Snapshot frames (`-M`, `display-message -t`) reproduce what a Ghostty client of the same server shows: normal, alternate screen, copy mode, and after resizing a non-active pane; the size belongs to the captured pane; pane text cannot forge the begin, end or refused line | — | View `approximate` (RC4 not met while approximate) |
| P-T9 | A `COCKPIT_INPUT_FRAME_BYTES` frame fits the client message limit | — | Lower the constant (Q6 exception); the limits digest changes; re-run P-T9 and B2 at that commit and record them with the new digest; only those records count for the entry (B4) |
| P-T10 | Observation at the §15 intervals does not change `session_attached`, client lists, window size, or trigger `destroy-unattached`; a Ghostty tmux client keeps working with unchanged size | — | Not accepted |
| P-T11 | Two Projects (two temp repos, one pane each on one admitted server): input granted to A reaches only A byte-exactly; B stays empty; grouping correct | — | Not accepted |
| P-T12 | Close tab, kill Chrome, kill cockpit, reconnect: panes keep `pane_pid`; no byte replayed; a new grant (and after a cockpit restart, a new admission) is required | — | Not accepted |
| P-T13 | Partial failure inside TRUE: the target pane is killed, or the client is killed, between the begin line and the operation (by a concurrent mutator, 1,000 runs each), and a deliberately failing later command: the result is never `proven`; input is `unknown`; no byte is re-sent. **Handed-then-lost with revocation**, two fixture panes, 1,000 counted runs (§18.3.1): each client is killed right after tmux ran its `send-keys`, while `revoke --all` runs on grants for both panes; the receiving programs are held stopped until the completion, so every byte they read is read after it. Pass: each such delivery is reported `unknown` (never `accepted_by_tmux` without the end line) and listed in the completion with its connection; no delivery is re-sent; the bytes each pane received, all read after the completion, are exactly that pane's listed `unknown` delivery, once; no byte of a commit tried after the revocation's locked step is ever received. Route: the template part runs in `cockpit-tmux-qualify`; the handed-then-lost part runs in `cockpit-tmux-adapter` through the product `State` (§18.3.1). P-T13 passes only when both parts pass for the same client/server pair and limits digest | — | Input disabled (§19.1 B2) |
| P-T14 | `#{pane_last_output_time}` is a decimal time that advances when the pane prints | — | Last activity `unavailable` for that version |
| P-G1–P-G4 | Pinned Ghostty exposes list and an exact focus verb by stable id through a pid-addressed application object; after a relaunch Ghostty restores both windows with their ids (P-G4 fails as not produced otherwise); a product token whose Focus call succeeded before the relaunch reports `target_stale` after it, before and after a new Discover (that no script runs for it is shown by the adapter unit tests); denied/not-determined consent detectable without prompting outside Discover; focus brings exactly the chosen terminal forward | — | §19.1 B3 |
| P-G5 | Measure the quit/relaunch window between the generation read and the script within B3 | — | Any observed launch or focus of a new process fails B3 (a relaunch here gets a new pid; the same-pid takeover with a restored terminal is the §17 exception) |
| P-G6 | Through the product `focus.js` and argv (`/usr/bin/osascript -l JavaScript - <pid> <id>`, script on stdin), each case with the frontmost application, its frontmost terminal id (list output) and a screenshot recorded before and after, and the process list before and after: (1) **positive control first** — a live qualified Ghostty with two synthetic terminals: focusing each by id makes exactly that terminal frontmost (1,000 alternating runs); a run where this fails makes the whole condition invalid; (2) exited pid → `process_gone`, no process started, frontmost unchanged (1,000 runs); (3) the pid taken over by a non-Ghostty fixture process (the harness cycles pids until the old pid is reused; the product script is run on it through the test-only pause between the generation read and the script) → no application activated, no focus change, result `stale`; (4) the pid taken over by a new Ghostty generation (relaunch placed at the old pid by the same pid cycling) with fresh terminals whose ids differ from the old one (windows Ghostty restored are closed first) → no focus change in the new process, result `stale`. A post-run `stale` alone does not pass any case; the before/after observations must show no focus or activation | All four cases produced and observed as stated | Any case not produced by the harness (recorded as "not produced"), or observed otherwise → P-G6 not passed: §19.1 B3 |
| P-G7 | The working directory that `list.js` reports follows a `cd` in the terminal's shell, and the cockpit reclassifies the terminal on the next Discover | — | Ghostty grouping only through bindings; RC1 (Ghostty grouping) not met: §19.1 B3 |
| P-C1 | Chrome sends `Origin` on same-origin POST and WS to `127.0.0.1`; the fragment never appears in requests or logs; `sessionStorage` is port-scoped; a synthetic code opened through `/usr/bin/open` is exchanged once and a second exchange fails | — | Not accepted |
| P-C2 | A page on another local port cannot `fetch`/WS the cockpit | — | Not accepted |

A condition not run is reported as **not proven**, never as passed.

#### 18.3.1 P-T13 handed-then-lost harness

The test `cockpit::tmux::outside::p_t13::p_t13_handed_then_lost_revocation` (with the test-only `State` access in `cockpit::server::outside`) runs in `cockpit-tmux-adapter` and is listed in that entry's fixed test list (`adapter_tests` in `scripts/test-outside.sh`). It uses the product `State` (views, frames offered from the adapter's capture, `grant`, `commit`, `deliver`, `revoke(None)`, the call behind `revoke --all`) and the pinned fixture adapter on the isolated server, with two recorder panes. Test-only `#[cfg(test)] pub(in crate::cockpit)` items let it build that adapter, the spawner wrapper and the probe below; nothing is added to the release build. The harness hash of the `tmux-adapter` group covers this test's file and the product `State` files it drives. This entry records the unrestricted input set only (`restricted_input = false`); a pin with the restricted set needs this part recorded at that digest, which this entry does not offer yet.

**What is observed.** Arrival is the tmux acceptance defined in §9.5. The harness does not rely on when tmux would run a queued command: it puts the client loss right after `send-keys`, so each delivery has arrived exactly once before the revocation starts, and it checks that nothing else is ever received by either pane in the run. It also holds each recorder stopped from before the delivery until after the completion, so every counted run matches real bytes read after the completion against the completion list.

**Recorder.** A dedicated recorder per pane: the pane process is `/bin/sh`, which sets `stty raw -echo`, starts `/bin/cat >> <tag>.bytes` as a background list reading the terminal through a duplicated descriptor, writes the `cat` pid, and waits for it. Without job control the `cat` stays in the shell's process group, the terminal's foreground group. The `cat` is not the pane process because the tmux server sends `SIGCONT` to a pane process that stops (other than for `SIGTTIN`/`SIGTTOU`), and the terminal-stop signals sent to a pane process, whose process group is orphaned, are discarded; a stopped child is seen only by its parent shell, which without job control does not resume it. Every run starts on a drained recorder (each new recorder is drained once when it is created, and every run ends with a drain), so the terminal's input queue is empty; the harness then checks that the pane is live with the same shell pid and that the recorded pid is still a `cat` whose parent is that shell, sends it `SIGSTOP`, and checks with `ps -o stat= -p <pid>` that it is stopped (`T`) before `T0`. Every signal is sent only after the same identity check, and whatever a run leaves, the harness resumes every recorder it still tracks (a recorder is tracked from its creation until its exit is seen) before it stops the server and waits until each `cat` has exited; a `cat` that does not exit fails the test and is not signalled, because without its pane it cannot be told apart from a process that reuses the pid. Each payload is a fixed 16-byte marker unique to the run, the pane and the delivery; each pane receives at most one delivered payload while stopped, far below the terminal's input buffer. Every drain waits for the sentinel it sent itself, counted cumulatively on that recorder (as `drained_nth` does), never for an earlier one.

**Fault point and probe.** A test spawner wraps the product `System` spawner. For input invocations only, it passes a copy of the product argv in which `wait-for -S <ready_i> ; wait-for -L <channel_i> ; wait-for -U <channel_i>` is inserted right after the `send-keys` command, before the end line. The wrapper requires exactly one `send-keys` in the innermost TRUE branch, directly followed by the end line, and checks that the copy minus the inserted text equals the product argv; every other invocation passes unchanged. The copy goes through the same `System` launch, output collection and `classify`, through a test-only `spawn_probed` that also returns a probe: a handle to the collector's stop flag, and the collector's own record, made at the branch it took, of why it killed the child (the stop flag, the deadline, another failure such as too much output, or not killed), the monotonic instant its wait for the child succeeded and the signal that ended the child (none if the wait failed), and whether the probe had asked for the stop. The product maps both kill causes to `unavailable` as before.

**The run judge.** One function decides every run: it takes the bytes each recorder read in the run (per pane), the run's table of started deliveries (pane, connection, delivery ID, payload, reported outcome), the payloads of the refused commits, and the completion list when there is one. Every byte check of a run is the matcher inside it: each pane's bytes must be a concatenation of payloads of that pane's started deliveries, each at most once, and in a counted run exactly its listed `unknown` delivery, once; a refused, other-pane or other-run payload, an unlisted delivery or a repeat fails. The judge makes no other comparison of the bytes. Besides the bytes it requires every started delivery to have an outcome, a killed client's delivery to be `unknown` and an `accepted_by_tmux` delivery's client not to have been killed; in a counted run every delivery is `unknown`, its client killed by the harness's own stop and ended by `SIGKILL`, and the completion lists exactly them, `unknown`; when a run set aside has a completion, it lists only started deliveries (those still in flight at the locked step), each once, with the outcomes their records report. After every run the number of input clients launched since the harness started must equal the number of deliveries it handed to `deliver`.

**Controls before the counted runs.** (1) Ten runs with the same insertion, the recorder running and no revocation: after `ready`, and 200 ms later, the record is still in flight and the probe shows the collector has not finished; after the harness releases the channel, the delivery is `accepted_by_tmux` with a zero exit and the judge accepts its payload once. This shows the client really waits on the lock and the insertion alone does not cause `unknown`. (2) One run as below, not counted itself, whose real per-pane bytes are passed to the judge exchanged between the two panes, with the started deliveries and the completion list unchanged: the judge must reject it (and accept the bytes as received). A mutation that removes the matcher from the judge fails this control.

**One counted run.** Each run first refreshes the adapter's observation of both panes (outside the measured steps, so no view meets an expired observation), then opens a new session, two new views of that session and two new grants, and closes the views of the previous run (`revoke(None)` removes the session and leaves its invalidated views until closed).

1. The harness holds `wait-for -L <channel_i>` for both channels and stops both recorders as above. It records instant `T0`, then commits both deliveries and hands them to `deliver`. Both deadlines (the collector's and `deliver`'s `TMUX_COMMAND_TIMEOUT`) start after `T0`. It waits on `wait-for <ready_i>` for both clients (tmux keeps a signal sent before the wait): `send-keys` has run and each client is blocked on the held lock.
2. It starts `revoke(None)` and waits until both views are invalidated (the locked step has run). Both records must still be in flight. From each old grant it tries a `commit` with a new delivery ID and its own payload: both are refused `revoked`, and the spawn count is unchanged. `revoke` must not have returned yet.
3. It sets both probes' stop flags. Each probe must report the kill cause "stop flag", the harness's own request (the probe records the request as its own only if it set the flag the product also sets first, so an earlier product stop keeps its origin), a reap instant before `T0 + TMUX_COMMAND_TIMEOUT` and a child ended by `SIGKILL`.
4. When `revoke` returns (instant `C`, taken in the task that called it as the call returned, same clock, after both reap instants), the completion lists exactly the two original `(connection_id, delivery_id)` pairs, each `unknown`, and both records read `unknown`. Each recorder file still holds none of the run's bytes.
5. After `C` both `deliver` tasks have returned. The harness releases both channels and must take each lock again (both queues have passed or dropped their commands), then releases them, resumes both recorders (`SIGCONT`) and drains each. All bytes read in this step were read after the completion.
6. The judge accepts the run, and the spawn count rose by exactly two.

**Not produced and recovery.** A run is **not produced** only when an observation could not be made: a bounded wait (1 s) for `ready` or for the invalidation expired, or a probe reported the deadline or a reap at or after `T0 + TMUX_COMMAND_TIMEOUT`. Any other departure fails the test: in particular a delivery that has an outcome before step 3, unless its client's probe reported the deadline or a late reap, and a probe that reports another kill cause, no kill, or no reap after step 3, or a stop that is not the harness's own ending in `SIGKILL`, which fail even when a reap is late. When a run set aside has a completion, every delivery it lists was reaped no later than `revoke` returned. Before such a run is set aside the harness also checks, within the same bound, that every record has its outcome before it releases the locks. Before such a run is set aside, the harness sets the stop flag of every started client and waits, within one bound (5 s) that also covers the return of `revoke` if it was started, until every committed delivery's `deliver` task has returned, so each record has its outcome and none can still spawn, and every started client's probe has reported the reap; only then does it release the locks and take each again, resumes both recorders and drains them, and passes the bytes to the judge with the run's started deliveries (and the completion list if `revoke` returned). A `revoke`, deliveries or clients that do not settle within that bound, a lock that cannot be taken again, a recorder that cannot be drained, or bytes the judge rejects fail the test; such a run is never set aside. Only after a clean drain does it close the views, kill both recorder panes and split new ones (new pane IDs), and go on. The test runs until 1,000 runs are counted and fails at the first failing run or at the 100th run not produced. It emits the control, counted and not produced counts (with the reasons) whether it passes or fails, after the server has stopped; every counted run has bytes read after the completion.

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
5. Revoke: input disabled immediately; the completion lists the deliveries
   that were in flight, `accepted_by_tmux` as "arrived" and `unknown` as "may
   still arrive". Before the step the operator notes the recorder's length;
   the browser's sent input frames (bytes per `(connection_id, delivery_id)`)
   and their results, with the completion list, give the expected bytes: the
   bytes appended to the pane are exactly the deliveries reported
   `accepted_by_tmux` and each delivery listed `unknown` at most once or not at
   all, and nothing else. Right after the click, before the `revoked` result
   appears, the operator clicks the pane's input area and types a marker: the
   input area is already disabled, and DevTools shows no sent `input` frame
   for it and the pane gets no bytes; a run in which that window could not be
   observed is not proven. If the frames or results cannot be obtained, the
   step is not proven. The view of a revoked session is cleared and shows no frame after
   `revoked`.
6. Regrant on the same tab, then send a frame carrying the old grant id (DevTools):
   refused; the new grant's input arrives.
7. Two tabs on A and B with grants; `rrx cockpit revoke --all` while typing in
   both: the completion lists the deliveries in flight with their connection.
   With the recorder lengths noted before the step and the sent frames and
   results matched by `(connection_id, delivery_id)` as in step 5, each pane's
   appended bytes are exactly its `accepted_by_tmux` deliveries and each of its
   listed `unknown` deliveries at most once, and nothing else. After the CLI
   reports completion, a confirmation marker typed in each tab produces no sent
   `input` frame in DevTools and no bytes. If the frames or results cannot be
   obtained, the step is not proven.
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
| Real-machine | B1 (valid run recorded), B2 (incl. P-T2, P-T5), P-T1, P-T6, the template part of P-T13, B3 (incl. P-G1–P-G7), all through the product template and script modules, so the qualified argv is the product argv |

Branches when a condition is not met (no condition has been run yet):

| Result | Stop | Ask the operator |
| --- | --- | --- |
| A B1 positive control did not fire | Nothing beyond the run; the run is invalid and no version can be added until a valid B1 is recorded | — (fix the harness and rerun) |
| B1 valid, any product argv wrote a marker | Nothing stops (Q7). The record is cited by the `admit` warning | — |
| B2 / P-T5 / P-T2 / P-T13: any byte to a non-matching pane or new generation, a cohort with no matching delivery, or a `proven` result after a partial failure | Input path (#120 input, #121 grant/input). No fallback to check-then-send. The view continues only if the snapshot/tail isolation part passed. RC4, RC5 not met | Whether to redesign the input guard or defer the release |
| P-T1: `-N` started a server | All tmux I/O for that version | Whether another tmux version should be qualified |
| P-T4: a new server at the same path can keep `(dev, ino)` | Nothing stops; the inode-reuse residual (§17) is recorded as applying to every restart and shown in the `admit` warning | Whether that residual is acceptable for release |
| P-T6: pane id reused | Input path | Whether to redesign pane identity |
| B3 / P-G1–P-G7: launch observed, focus of a new process, wrong focus, a token from an earlier generation not refused, no exact verb, no pid-addressed object, cwd not followed, prompt outside Discover, a P-G6 positive control that did not focus the chosen terminal, or a P-G6 case not produced or showing a focus or activation | Ghostty part of #120 and #121 for that version. RC1 (Ghostty) and RC4 (Ghostty focus) not met | Whether another Ghostty version or a different focus mechanism should be designed |
| P-T7 failed and its restricted-set condition failed | Input path for that entry | Whether to qualify another tmux version |
| A required record (B2, P-T9, …) carries a limits digest other than the entry's | The entry is not added | — (re-run at the final constants) |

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
| Files | `src/cockpit/tmux/{spawn,listing,admission,identity,guard,observe,snapshot,input}.rs`, `src/cockpit/sanitize.rs`, `src/cockpit/ghostty/{adapter,plist}.rs`, `src/cockpit/limits.rs` (proven versions), `scripts/test-outside.sh` (`cockpit-tmux-adapter`, `cockpit-tmux-visual`), `doc/verification/issue-120.md` |
| Tests | T-TMUX-ENV, T-SOCK, T-ADMIT, T-PROVEN, T-UNKNOWN, T-STALE, T-SANITIZE, T-INFER, T-GHOSTTY-CLOSED and T-GHOSTTY-GEN (adapter level), each with a fake spawner and its mutation |
| Real-machine | P-T4, P-T7, P-T9, P-T14, the adapter part of P-T8 and the handed-then-lost part of P-T13 via `cockpit-tmux-adapter`, and the visual part of P-T8 via `cockpit-tmux-visual` at the same commit and digest; then the B4 change adding the qualified versions. That change enables the versions for #123 on the product path; the release is not accepted until #123 passes, and a #123 failure removes the version |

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

### 20.1 Round 5 (Sol/high)

"Exists?" was checked against the design and code at
`40dfaea74a93f37be07159bcf3078f0bd7c8d033` by reading only; no SQLite, tmux,
Ghostty or Chrome was run for this round. The reviewer's SQLite opcode
observation (Medium 4) and tmux manual reading (High 2) are cited as the
reviewer's. Round 5 is the last review round; the design is frozen after these
closures, and the items marked "follow-up Issue" are not closed here.

| # | Finding | Exists? (evidence) | Closure | Test |
| --- | --- | --- | --- | --- |
| 1 High | `admit`'s checked socket and the connected server can differ; `unadmit` does not stop prepared sends | Yes (design): `lstat` and `tmux -S` connect are separate operations; the first query is unguarded; the previous §17 named only inode reuse; the previous §10.2 had no commit point for admissions | The directory check (root-owned sticky `/tmp`, UID-owned 0700 `tmux-<uid>`, recorded `(dev, ino)`) before first contact and every command, so only same-UID or root can swap; the swap window at first contact and later commands is a stated Q8 residual (§10.2, §17); the `admit` warning states that hooks and aliases can change the meaning of guards, operations and replies; admissions live in the Authority, each command commits under the lock just before spawn, and `unadmit` completes only after in-flight commands end (§10.2) | T-ADMIT (directory changes, `unadmit` with prepared and committed commands, warning text) |
| 2 High | Revocation completion cannot prove tmux finished an `unknown` send | Yes (design): the previous contract said no command carrying the input "is running or can start" after completion; a killed client does not withdraw a command tmux already queued | Completion guarantees only "no new send starts" and "every started send has an outcome"; `unknown` may still be executed by tmux, at most once; same wording in AC10, §9.5, §17, §18.4 steps 5 and 7 and the UI ("may still arrive") | T-COMMIT (handed-then-lost on two targets during `revoke --all`), P-T13 (handed-then-lost: bytes read after the completion matched against the completion list, §18.3.1) |
| 3 Medium | Ghostty focus generation is not fixed by the pid; post-run `stale` cannot undo a focus | Yes (design): `focus.js` receives only the pid; the previous P-G6 covered only exited pids | P-G6 rewritten: positive control with the product script, exited pid, pid taken over by a non-Ghostty process, pid taken over by a new Ghostty generation; observation of focus/activation before and after; a post-run `stale` alone passes nothing; not produced or not observed → §19.1 B3 (§12.3, §18.3) | P-G6, B3 |
| 4 Medium | SQLite reads the body (and `root`) before the budget decision | Yes (design): the previous §5.4–§5.6 used `length(CAST(c AS BLOB))` and selected `root` in the Projects scan; rusqlite 0.37 `bundled` (`Cargo.toml:17`), `libsqlite3-sys` 0.35.0 (`Cargo.lock:434–435`) | Sizes only by `octet_length(c)`, text only by `CASE WHEN octet_length(c) <= cap THEN c END`; `root` fetched with the body for admitted rows only; Task key sizes checked before the key sort; long keys on a seek path stated as a same-UID residual; `sqlite_version()` ≥ 3.43.0 asserted (§5.3–§5.6, §5.9, §17). T-A-PURE-SRC becomes an allowlist of reachable items with alias resolution | T-A-WORK (64 × cap body, `root`, worktree, branch, keys; mutations `length(CAST …)`, `root` in scan, sort before size check), T-A-PURE-SRC (mutation `reconcile_one as settle` via a helper) |
| 5 Medium | Empty key skipped on the first page; lookahead rule contradicts the decode plan | Yes: primary keys are plain `TEXT` (`src/state/schema.sql:2`, `:8`, `:15`), so `''` can be stored, and the previous first-page bound `id > ''` excluded it; the previous steps 6 and 9 conflicted | First page has no key condition, continuation pages `id > after`; candidates are raw rows 1..=`maximum`, the lookahead is raw row `maximum + 1` whether valid or not; invalid rows (incl. `''`) counted once on the consuming page (§5.2–§5.6) | T-A-PAGE (`maximum = 1` with `''`, bad version, valid rows; mutations `id > ''` and lookahead after valid rows) |
| 6 Medium | `Paused` Goal with a `running` run shown `active`; Phase from `kind` only and only for `running` | Yes: the lifecycle allows `Pause` on a non-terminal Goal (`src/state/runtime/goals.rs:503–506`); the scheduler selects steps only for `RUNNING` Goals (`src/state/execution/pipeline/schedule.rs:187`); the existing status reader returns step kind and state (`src/state/execution/pipeline/status.rs:115–122`) | `running` is `active` only under an accepted Analyzing/Running Goal, else `unknown`; the step probe runs for every scope-equal run and returns `{kind, state}`; the UI shows "executing" only from `state` (§5.2, §5.6, §5.7) | T-A-PIPE (Pause through the lifecycle, held step, retried attempt), T-A-STATE |
| 7 Medium | An observed parent change leaves old waits valid until publication; discover failures not invalidating | Yes (design): the previous §6.4 invalidated on a *published* Goal row; `Absent` / `Invalid` had no invalidation | Invalidation at reception on any page, published or partial; discover `Absent`, `Invalid`, malformed `Hello` and timeout invalidate all scopes; only a chain started after the invalidation clears it (§6.1, §6.4) | T-FRESH (gap cases a–c) |
| 8 Medium | Retention near the snapshot cap; selected Project progress | Yes (design) | **Follow-up Issue** (§17) | — |
| 9 Medium | Frame re-check and write start can be separated | Yes (design): the previous text re-checked and wrote without a mark and allowed "one write already started" without defining the boundary | One frame boundary: the writer's locked re-check that sets a write-in-progress mark; invalidations abort marked writes, incomplete WS messages are never delivered, completion waits for the mark to clear; AC11 and the completion rule use this boundary (§9.5) | T-FRAME-REVOKE (three points × revoke and identity change, real WS client in `cockpit-serve`), §18.4 step 5 |
| 10 Medium | Qualification records not tied to final constants and version pairs; fallback not tested; step number | Yes (design): entries were version strings; B4 did not tie the re-run B2 to the lowered constant; P-T7 fallback had no condition; P-T7 named §18.4 step 3, which is view-only | Entries are `{client, server, restricted_input, limits_digest}`; records name the pair and digest; P-T9 lowering re-runs B2 and P-T9 at the new digest; the restricted-set condition checks every allowed byte and refuses every other through the product input path; P-T7 names steps 4, 6 and 7 (§9.5, §10.3, §15, §18.2–§18.3, §19.1) | T-PROVEN, P-T7, P-T9, B4 |
| 11 Medium | `Clear` does not fix the confirmed Project/Goal versions, target and worktree | Yes (design): the previous `TerminalBindingClear` carried only `id`, version and `expected_target_key` | `unbind` uses the same confirmation and post-`y` re-read as `bind`; `TerminalBindingClear` carries the Project and Goal versions; refusal keeps the record Live (§7.2 steps 7–8; AC14) | T-BIND-CAS, T-BIND-CONFIRM |
| L1 Low | `unknown` reasons too coarse | Yes | **Follow-up Issue** (§17) | — |
| L2 Low | Completion entries not attributable across connections; late completion | Yes (design): entries were `{delivery_id, outcome}`; `delivery_id` is per connection | Entries carry `connection_id`; a completing record is the record object, first outcome wins; late or duplicate completions affect nothing else (§9.5) | T-GRANT-RACE (attribution, late and duplicate completion) |
| L3 Low | Bounds on retained frame ids and Discover JXA children | Yes (design) | **Follow-up Issue** (§17) | — |

### 20.2 Round 4 (Sol/high) and the operator decisions of 2026-11-27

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

### 20.3 Round 3 (Sol/high)

| # | Finding | Exists in code? | Closure | Test |
| --- | --- | --- | --- | --- |
| A1 Medium | Cursor advanced past a `pack` cut skips Projects | Yes: `pack` returns a prefix (`src/state/runtime/read.rs:46–65`); the previous draft advanced to the last scanned id | Cursor = last final row; lookahead never consumed; zero-row pages advance only past final rows (now §5.3 steps 9–10) | T-A-PAGE |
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

### 20.4 Rounds 1–2 (still closed)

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
