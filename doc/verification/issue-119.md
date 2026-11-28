# Issue 119 verification record: rrxd cockpit projection and client sweep

Design: `doc/design/issue-117-cockpit-design.md` (frozen at `fcb67b28`).
Carried conditions: `doc/verification/issue-117.md`, rows marked #119.

## Design deviations and residuals

Each line is a difference from the frozen design, or a residual that the
implementation does not close, with the reason.

- **Long Project `root` → invalid row.** A Project whose `root` is longer than
  `COCKPIT_PATH_BYTES` is counted in `invalid_rows` and consumed, and nothing of
  it is returned; §5.4 says `Withheld(TooLarge)`. The `version` column is stored
  after `root`, so its exact value cannot be read without the overflow pages of
  the long `root`, and a returned row needs its exact version.
- **Run branch after an oversized run worktree stays withheld.** When a run's
  `worktree` exceeds `COCKPIT_PATH_BYTES`, its `branch` is `Withheld(TooLarge)`
  even if the branch itself is short (§5.7 decides each by its own value).
  `branch` is stored after `worktree`, so reading it needs the worktree's
  overflow pages.
- **Count caps per generation.** Each scope holds two generations, the
  published chain and the chain being read, and each generation keeps every
  count cap on its own: a chain holds at most its scope cap, and for a global
  cap at most what the cap leaves after the other scopes' rows of the same
  generation (`row_limit` in `projection.rs`). The snapshot therefore holds at most
  `COCKPIT_HELD_PROJECTS`, `COCKPIT_HELD_GOALS` and `COCKPIT_HELD_TASKS` rows
  (`COCKPIT_GENERATIONS` = 2 times each cap), and `COCKPIT_SNAPSHOT_BYTES`
  bounds the bytes of both generations together. A page that takes a chain
  past its cap ends it: the rows within the cap are published and the scope is
  marked `truncated`, with those rows left current; a chain already over the
  room a global cap leaves (other scopes grew since its last page) is cut to
  it the same way. Publishing keeps the child scopes of the rows the new list
  still holds. §6.4 lists `truncated` among the ends that invalidate a scope;
  that is kept for byte truncation, where the partial rows are dropped. This
  replaces counting distinct ids over both generations, which published an
  empty chain when a full list gained one leading row (Sol r2 High 1).
- **Global cap shortage keeps the published list.** When other scopes' rows
  leave a global cap (`COCKPIT_CACHE_GOALS`, `COCKPIT_CACHE_TASKS`) too little
  room and the cut chain would hold fewer rows than the scope's published list,
  the chain is discarded, the published list and its child scopes stay as the
  last observation, and the scope is marked `truncated` until a later chain has
  room (Sol r3 Medium 1); a cut by the scope's own cap still publishes the rows
  within it.
- **Sweep deadline.** `COCKPIT_SWEEP_DEADLINE` only decides whether a new turn
  starts. A started turn, the first included, runs to its end within
  `COCKPIT_DISCOVER_TIMEOUT` and `COCKPIT_REQUEST_TIMEOUT`; no turn is cut by
  the deadline. When rrxd is slow, progress comes first: one sweep can outlast
  the deadline by the stage timeouts of its last turn (§6.2 bounds a sweep by
  the deadline alone).
- **Rotation bound.** The §6.2 formula counts the pages of held rows. A chain
  reads every raw page up to its end or up to the page that holds its
  (cap + 1)-th returned row, which it reads and cuts; so a scope with more rows
  than its cap reads `floor(cap / COCKPIT_PAGE_MAXIMUM) + 1` pages of returned
  rows. Raw pages whose rows rrxd all consumes without returning them (Removed
  or invalid rows) or partly consumes are read in that span as well, and
  byte-cut pages add their own. T-SWEEP measures the formula plus the filtered
  raw pages at design scale, and `t_sweep_count_cap_reads_the_page_past_the_cap`
  checks a scope exactly at its cap, one row over it, the cap followed by empty
  raw pages, and mixed raw pages at and past the cap.
- **Outside entry.** The endpoint tests are not `#[ignore]` (§18.2 names
  `-- --ignored`): the host `cargo test` (`scripts/local-ci.sh`) runs them with
  the rest. `scripts/test-outside.sh rrxd-endpoint` is how a Claude session
  runs them outside its sandbox; it runs them by exact name and fails unless
  each named test reports `ok` and the result line counts all of them. It lists
  every test that binds the endpoint in process without the built `rrx`
  binary. `cli::daemon::tests::c_s1d_stop_without_response_is_unconfirmed_and_refusal_is_failed`
  calls `ControlEndpoint::bind` and
  `c_s1d_serve_exits_unsuccessfully_after_a_pending_stop` binds through
  `serve_with_environment`, but both hold a `Root` whose drop runs
  `rrx daemon stop` with the built binary; they and the other daemon tests,
  which start the binary, stay in the host run.
- **Columns read without a size check.** The probes guard every column they
  select with `octet_length` in a `CASE`, including the run keys before
  `state`, `worktree` and `branch`, the step columns before `kind` and `state`,
  and the `project_id` compared by the Goal, Task and cursor lookups. What
  remains is what SQLite reads to evaluate a lookup: index keys compared on a
  seek path (Project, Goal, Task, run and step keys; the §17 long-key residual,
  bounded by one seek's comparisons), the `kind` term of the run probes
  (CHECK-constrained), and the step `seq` and `attempt` read from the primary
  key index for `ORDER BY`.
- **Read amount checked by bytecode, not by counting pages.** T-A-WORK does not
  count the pages a read visits. The page counter needs SQLite's status API
  (`sqlite3_db_status`), which the workspace cannot call
  (`unsafe_code = "forbid"`), and the replacement by `dbstat` and `0xff` fault
  injection mixed the overflow chains of different b-trees (`dbstat.path` is
  relative to each b-tree) and let a value read first pass within its slack
  (Sol r2 Medium 2). Instead, `t_a_work_bytecode_reads_sizes_before_values`
  runs `EXPLAIN` on every SQL text the readers prepare, taken from the same
  constants and functions (`*_SQL`, `Scope::scan_sql`, `goal_run_sql`,
  `task_run_sql`). For each size-checked column (bodies, the Project `root`,
  run `worktree` and `branch`, keys outside the scope, scan keys, and every
  column a guard must read first) each `Column` that loads the value must
  follow a size-only `Column` (`OPFLAG_BYTELENARG` from `octet_length`, or
  `OPFLAG_TYPEOFARG`) of each guarding column whose result feeds a conditional
  jump over the value read; size-only columns must never load their value; and
  only the Tasks scan, after the inventory, may sort. Negative controls in the
  test apply `length(CAST(...))`, an unguarded SELECT, a dropped root guard and
  a sorted inventory, and each is reported. The register tracking follows
  functions and copies of the size forward and does not track a register
  reused in between. The VM-step and decoded-body counters at 64 × the caps,
  with the lookahead row, are kept.
- **Long keys.** The seek and comparison reads of a long index key stay the §17
  residual and are not measured. The bytecode check confirms that each scan
  SELECT loads a key's text only behind `octet_length(id)<=:key_cap`
  (Projects and Goals pages), and that the Task inventory reads only the sizes
  of Task keys and does not sort, before the Tasks scan sorts them. A long Task
  key is refused by the inventory before any body is decoded.
- **Goal-kind pipeline run.** T-A-PIPE still creates the Goal check run by a
  direct insert and holds it through `pipeline_hold`. `pipeline_claim_run`
  claims a Goal run only when every Task of the Goal is complete and the run's
  base is the last Task release (a `task_release` journal `done`), and only on
  a free Project slot. Reaching that needs the Task run's implement, test,
  review and release steps to complete; the fixture holds its Task run
  instead, which also keeps the Project slot occupied.
- **Discovery on the blocking pool.** `RrxdTransport` runs `endpoint::discover`
  on the blocking pool so that `COCKPIT_DISCOVER_TIMEOUT` ends the wait. At
  most one discovery runs: one left running by an earlier timeout or a dropped
  sweep is awaited within the next discovery's own timeout and its result
  discarded before a fresh discovery starts, so a stalled file system reports
  `rrxd_unavailable` through that timeout and never stacks blocking threads.
  No test stalls a file system.
- **Sweep byte budget.** The framing newline of each response counts toward
  `COCKPIT_SWEEP_BYTES`, so a sweep of full pages stops at 15 requests. Without
  it, 16 × `READ_PAGE_BYTES` equals `COCKPIT_SWEEP_BYTES` and the byte budget
  could never end a sweep.
- **T-A-PRIVATE sources.** Markers are placed in records, usage, audit,
  scheduler attention, quota rows, the Goal execution profile, pipeline run and
  step bodies, and a managed operation with its readiness row. Those two rows
  are written by granting the private binding permit on the test connection
  and dropping `binding_operation_allocation`, which needs a composed Workflow
  contract. Reads of every table outside the reader set are denied for every
  page of every chain and for the whole sweep behind the overview.
- **T-A-PURE refusals.** The repeated refusals include each reader's typed
  refusal: a stale or missing cursor for each scope, the Projects and Tasks
  `ReadKeyUnrepresentable`, and the Tasks `ReadProjectionTooLarge`.
- **T-A-COMPAT.** The existing reader tests are bound to the final SHA by
  running them there and by an empty `git diff --stat` of their files, recorded
  below.

## Verification results

To be filled in by the orchestrator at the final SHA.

| Check | Command | SHA | Result |
| --- | --- | --- | --- |
| Host build and tests | | | |
| Outside entry | | | |
| Mutations | | | |
| T-A-COMPAT diff | | | |
