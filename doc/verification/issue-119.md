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
- **Count caps over both generations.** A scope holds at most its cap of
  distinct rows over the published and the in-progress chain together; global
  caps sum these per scope. A page that would cross a cap ends the chain: the
  rows within the cap are published and the scope is marked `truncated`, with
  those rows left current. §6.4 lists `truncated` among the ends that invalidate
  a scope; that is kept for byte truncation, where the partial rows are dropped.
  When a new chain's ids are disjoint from the published rows, the chain can be
  published at the cap with fewer rows (possibly none); the next rotation then
  reads the new ids from the start.
- **Sweep deadline.** A later turn of a sweep is ended at
  `COCKPIT_SWEEP_DEADLINE` during discovery or while waiting for its response;
  it is not labelled, not invalidated and not backed off, and is resumed by the
  next sweep. The first turn of each sweep keeps only its stage timeouts, so an
  rrxd slower than the deadline still advances one page per sweep. An exchange
  ended by the deadline can leave one rrxd handler running until its bounded
  read ends, like a timeout but without `COCKPIT_TIMEOUT_BACKOFF`.
- **Rotation bound.** The §6.2 formula counts the pages of held rows. Raw pages
  that carry only rows rrxd consumes without returning them (Removed or invalid
  rows) add `ceil(raw / COCKPIT_PAGE_MAXIMUM)`, and byte-cut pages add their
  own; T-SWEEP measures the formula plus the raw pages.
- **Outside entry.** The endpoint tests are not `#[ignore]` (§18.2 names
  `-- --ignored`), so the host `cargo test` and `scripts/local-ci.sh` run them
  as well. `scripts/test-outside.sh rrxd-endpoint` runs them by exact name and
  fails unless each named test reports `ok` and the result line counts all of
  them. The daemon lifecycle tests (`cli::daemon::tests`) also bind the
  endpoint, but they start the built `rrx` binary and stay in the host test run.
- **Columns read without a size check.** The probes guard every column they
  select with `octet_length` in a `CASE`, including the run keys before
  `state`, `worktree` and `branch`, the step columns before `kind` and `state`,
  and the `project_id` compared by the Goal, Task and cursor lookups. What
  remains is what SQLite reads to evaluate a lookup: index keys compared on a
  seek path (Project, Goal, Task, run and step keys; the §17 long-key residual,
  bounded by one seek's comparisons), the `kind` term of the run probes
  (CHECK-constrained), and the step `seq` and `attempt` read from the primary
  key index for `ORDER BY`.
- **Page counter method.** The workspace forbids `unsafe` code, so
  `sqlite3_db_status` is not called. T-A-WORK counts page reads by fault
  injection on a cold copy of the file-backed Store: a page counts when filling
  it with `0xff` changes the read's outcome; each b-tree page of the reader
  tables is tried alone, and an overflow chain through its first page with all
  its pages counted. It needs `dbstat` in the bundled SQLite and fails loudly
  without it. Bodies are compared just over their cap and at 4 × cap (the
  64 × cap bodies keep the VM-step and body counters); `root`, worktree, branch
  and keys at 64 × their caps.
- **Long keys.** Page reads with a key of 64 × `COCKPIT_KEY_BYTES` are printed
  for the first page and a continuation seek, and the extra reads over a key
  just past the cap do not grow with the number of scanned rows. A long Task
  key is refused by the inventory with no extra page reads.
- **Goal-kind pipeline run.** T-A-PIPE still creates the Goal check run by a
  direct insert and holds it through `pipeline_hold`. Claiming a Goal check run
  through the lifecycle requires every Task run released and a free Project
  slot, which the T-A-PIPE fixture does not reach.
- **Discovery on the blocking pool.** `RrxdTransport` runs `endpoint::discover`
  on the blocking pool so that `COCKPIT_DISCOVER_TIMEOUT` ends the wait. A
  discovery that outlives its timeout is kept; until it ends, discovery reports
  `rrxd_unavailable` and opens no other connection. No test stalls a file
  system.
- **Sweep byte budget.** The framing newline of each response counts toward
  `COCKPIT_SWEEP_BYTES`, so a sweep of full pages stops at 15 requests. Without
  it, 16 × `READ_PAGE_BYTES` equals `COCKPIT_SWEEP_BYTES` and the byte budget
  could never end a sweep.
- **T-A-PRIVATE sources.** Markers are placed in records, usage, audit,
  scheduler attention, quota rows, the Goal execution profile and pipeline run
  and step bodies. Managed-operation and readiness rows carry no marker here;
  T-A-WORK denies reads of every table outside the reader set.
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
