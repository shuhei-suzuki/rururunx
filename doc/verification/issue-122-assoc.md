# Cockpit association verification

## Test deadlines

Association probes that exercise real Git in tests use a 60 s Git deadline
and a 60 s wait when they run in an association worker. This includes the
local-socket unbind test that replaces a repository at the same path. The
slow-path test uses a stat fake held by a channel, a 100 ms wait on Tokio's
paused clock for the stalled call, and a 60 s real-time wait for later
polls. Production keeps the 2 s Git deadline and 3 s association wait.

## Step B1

The cockpit probes worktree identity with fixed Git argv and a cleared
environment. It matches Registered Projects by common Git directory and
base-root commits, records moved and mismatched keys, and resolves published
Task locations by directory device and inode. The tmux overview and Ghostty
Discover display labelled associations and the current tmux observation can
surface a rule-derived wait. Terminal Goal, Issue, Task and Phase are unknown
with the empty binding input.

| Test | Property | Mutation that must fail |
| --- | --- | --- |
| T-ATTR `t_attr_requires_both_repository_facts_and_keeps_matching_projects` | Repository equality needs both facts. Distinct valid base refs can produce several matching Projects. An unchecked base yields unknown. A detached HEAD still allows repository matching. | Accept a path alone, ignore the common directory, pick the first matching Project, or treat an unchecked base as a non-match. |
| T-ATTR `t_attr_uses_projected_worktree_candidates_without_linking_the_terminal` | A symlink to one worktree resolves to its runtime Task. A subdirectory does not identify the root. Two Tasks are both visible as candidates. The four binding-dependent fields are unknown. | Take the first Task, compare path strings, copy runtime fields to the terminal, or emit details beyond the reply budget. |
| T-ATTR `t_attr_rederives_moved_and_mismatched_keys` | A new cwd and a moved linked worktree are detected. Replacing the base history produces a mismatch. | Reuse the first cwd, ignore the canonical root when detecting moves, or compare only paths. |
| T-ATTR `t_attr_projection_uses_current_published_pipeline_locations` | The association input includes a current published pipeline location and excludes a Task row invalidated during a partial refresh. | Use only stored Task locations or include unpublished or invalidated rows. |
| T-GIT-ENV `t_git_env_is_only_the_fixed_environment` | The fixed Git command sees the intended fixture despite conflicting inherited Git variables and PATH. | Remove `env_clear` or change the fixed environment. |
| `git_poll_limits_child_invocations` | A poll stops starting Git children at the configured bound. | Drop invocation counting or continue past the cap. |
| T-INFER `t_infer_only_accepts_current_visible_prompts_for_known_agents` | Only known agent prompts within the latest bounded screen can infer a wait. | Widen the agent list, exceed either tail limit, or accept an answered prompt. |
| T-INFER `t_infer_replaces_the_previous_visible_match` | The guarded observation exposes a rule and time and clears the wait on a new screen or a failed listing. The overview carries no captured text. | Keep a prior match, inspect lines beyond the limit, or include screen text. |
| `terminal_states_require_current_evidence_and_show_the_rule` | Exit status and qualified recent output produce labelled states. Old and future output yield unknown. | Infer activity from old or future output, or omit a rule ID. |

Step B2 covers verifying and applying a Live binding, the resulting terminal
Goal and Issue attribution, Task and Phase attribution scoped to its Goal,
terminal runtime wait attribution, and stale binding display for moved or
mismatched worktrees.

Git invocations share the configured count and deadline per association
poll. If the remaining budget cannot check all distinct candidate base refs,
Project attribution is unknown. For example, four distinct bases of one
common directory need nine invocations including the location probe.
Worktree candidate details that exceed the
overview byte budget report `overview_byte_limit`. Each displayed ambiguous
set contains its complete candidate list.

Worktree checks passed for Rust formatting, JavaScript syntax, diff
whitespace and a Node VM smoke check of source labels, ambiguity, escaping
and observation expiry.

Planned host verification: the association tests, the projection and tmux
regressions, the named mutations, and the headed browser flow with qualified
terminal adapters. The results below say which of these ran.

### Host results (macOS, base `1c32f0ff` plus the uncommitted step B1 diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 175 passed, 0 failed, 7 ignored. Every `cockpit::assoc` test ran and passed. The 7 ignored tests need a real tmux server or the macOS GUI and run through `scripts/test-outside.sh`: `qualify::ghostty::cockpit_ghostty_qualify`, `qualify::tmux::cockpit_tmux_qualify` and `tmux::outside::{p_t4_socket_path_and_restart, p_t7_input_bytes_and_restricted_set, p_t8_snapshot_modes_size_and_markers, p_t9_maximum_frame, p_t14_last_output_time}`. (Corrected in round 2: this row first said they were `cockpit::assoc` tests.) |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

The mutation runs and the full `scripts/local-ci.sh` run are pending.

Browser verification: NOT RUN (the headed Chrome check belongs to #123).

## Round 1 fixes (implementation)

Base `fb0d14e2`. The review found several defects of the same kinds: state
lost or kept too long, blocking work outside a deadline, and one shared
budget that a single item could exhaust. The fix changes the structure
instead of patching each case:

- Each association poll runs in a worker thread of its own, with a deadline
  for the caller and a bound on concurrent workers.
- Shared state is touched only under short locks.
- Every association records the projection epoch it read.
- Each terminal keeps its last verified key.
- Overview rows reserve a fixed-size summary before any detail.

Opus M1, M3, L1, L4 and the nits are left to the second run.

| Finding | Real | Change | Test | Mutation that must fail it |
| --- | --- | --- | --- | --- |
| Sol M1, Opus L2 (Git calls per poll, full history every poll) | Yes. Every cwd ran `check-ref-format` and `rev-list` for each base, so two Projects with 2 + 1 worktrees needed 9 calls against a cap of 8. Nothing was remembered between polls. | The location call no longer asks for HEAD. A poll lists `refs/heads/` once per common directory with `%(objectname) %(refname) %(worktreepath)`. That listing gives the base OIDs and the branch checked out in each worktree. Base names are compared with the listed refnames instead of being passed to Git, so `check-ref-format` is gone. `rev-list --max-parents=0 <OID>` results are cached by `(common_dir, OID)` for the server's lifetime (`COCKPIT_ROOT_CACHE`). The per-poll cap is unchanged. | `t_attr_classifies_two_projects_and_three_worktrees_in_one_poll`: all three classified with a budget of 7 (< 8), and the next poll with 5 (no history read). | List refs per terminal, read the history again for the second worktree, or drop the cache between polls. |
| Sol M2 (stale projection values) | Yes. The association copied the projection, and the overview checked only the pane observation. | The sweep numbers its association input with an epoch that changes only when the input changes. The epoch is recomputed lazily per snapshot revision. Each association records its epoch. The overview fetches the current epoch first, and a Discover fetches it after its poll. Values from an older epoch show `unknown` with the current reason. | `t_attr_drops_values_from_a_projection_that_is_no_longer_current` (assoc). `t_attr_association_epoch_follows_its_input` (projection): the epoch is unchanged when the same rows are read again, and changes on an rrxd failure with reason `rrxd_unreachable`. | Ignore the epoch when attributing. Bump the epoch on every revision. Keep the epoch after a failure. |
| Sol M3 (lost comparison base) | Yes. Every probe overwrote the kept key, and the pruning step dropped terminals that were missing from a listing. | Only a probe that read every candidate history replaces the kept key. Missing terminals are kept, evicted by recency beyond `COCKPIT_ASSOC_KEPT`. | `t_attr_compares_with_the_last_verified_key_across_failures`: verified, then location-only, then a listing without the terminal, then `mismatch`. Location-only at a moved path, then `moved`. | Keep an unverified probe as the base, or prune absent terminals. |
| Sol M4 (HEAD failure drops the location) | Yes. `--symbolic-full-name HEAD` fails on an unborn branch, and the whole record was dropped. | Location and branch come from separate calls (rev-parse, and the `for-each-ref` worktree path). | `t_attr_unborn_branch_keeps_the_location_and_project` (`checkout --orphan` in a linked worktree). | Resolve HEAD in the location call. |
| Sol M5 (hidden prompts, stale view header) | Yes. The Tail ran for panes in copy mode, and `openPane` fixed the header text. | `#{pane_in_mode}` is added to the fixed `PANEFMT` (no new template). A pane in a mode is not tailed. `renderTerminals` rewrites the open view's header (and the grant dialog fields) from each overview. A pane absent or expired in that overview shows no fields. | `t_infer_skips_a_pane_in_a_mode` (tmux). `t_tmux_cmdset` pins the new field. The header refresh was checked only with `node --check`; there is no automated JS test. | Tail a pane in a mode, or read the flag from another field. |
| Sol M6, Opus L2, L3 (shared lock, filesystem work outside the deadline, empty result when busy) | Yes. `try_lock_owned` returned an empty map. `canonicalize` and the Task `metadata` calls ran without a deadline while holding the lock shared by both adapters. | A worker thread runs each poll, and the caller waits up to `COCKPIT_ASSOC_TIMEOUT`. At most `COCKPIT_ASSOC_WORKERS` workers run at once. Locks protect only the root cache, the pending-stat set and the per-adapter kept keys, and are never held across Git or the filesystem. A poll stats at most `COCKPIT_ASSOC_STATS` distinct Task paths before the Git deadline. It skips a path whose stat is still running in another worker and then reports `task_paths_incomplete`. The poll returns `association_busy` or `association_timeout`. tmux keeps each pane's previous result while the pane's cwd is unchanged. | `t_assoc_slow_path_does_not_stop_later_associations`: while one tmux poll is stuck in a Task stat, a later tmux poll and a Ghostty poll both classify, and the stuck one returns `association_timeout`. | Hold one lock across a worker, wait on a path that another worker is stat'ing, or wait without a deadline. |
| Sol M7, Opus M2 (budget and candidates) | Yes. The association used the space left after the earlier rows, and the candidate list was repeated per pane and replaced by `unavailable` when it did not fit. | Each pane row reserves a summary (labels, reasons, counts) before any detail. Detail is capped at `COCKPIT_TERMINAL_ASSOC_BYTES` per terminal. Terminals name several worktree Tasks only as `ambiguous`, with the count and `listed_on_worktree_row`. One `worktree` row per worktree carries the list, or `ambiguous`, the count and `overview_byte_limit`. The full list stays reachable in the paged Goals and Tasks overview. Ghostty Discover uses the same functions. | `overview_keeps_every_row_and_the_ambiguity_of_a_large_worktree` (tmux, 2048 Tasks, above `COCKPIT_OVERVIEW_PAGE_BYTES`). `t_attr_uses_projected_worktree_candidates_without_linking_the_terminal` (the row lists both candidates; the summary keeps the count). | Attach the list to each terminal, size the association from the space left, or drop `ambiguous` and the count. |

### Corrections of the frozen design

- §8.2: the probe is `rev-parse --show-toplevel --git-common-dir --git-dir`.
  One `for-each-ref --format=%(objectname) %(refname) %(worktreepath)
  refs/heads/` per common directory and poll gives the base OIDs and the
  checked-out branch. `rev-list --max-parents=0 <OID> --` runs once per
  `(common_dir, OID)` for the server's lifetime. `git check-ref-format` is
  not run: base names never reach Git argv and are matched by exact refname
  equality, and a ref named `@{-1}` cannot exist. `%(worktreepath)` needs
  Git 2.23 or later.
- §8.1 and RC1: `ambiguous` always carries `count`. The candidate list goes
  on the worktree row. When it does not fit, the row carries the count and
  `overview_byte_limit`, and the list is in the paged Goals and Tasks
  overview.
- §8.4 and §10.7: `PANEFMT` also contains `pane_in_mode`. The visible-screen
  template is unchanged and runs only for panes not in a mode. A pane that
  enters a mode between the listing and the capture can still be captured
  once.
- §15: new constants `COCKPIT_ASSOC_TIMEOUT` (3 s), `COCKPIT_ASSOC_WORKERS`
  (4), `COCKPIT_ASSOC_STATS` (1024), `COCKPIT_ROOT_CACHE` (64),
  `COCKPIT_ASSOC_KEPT` (256) and `COCKPIT_TERMINAL_ASSOC_BYTES` (16 KiB). They
  are included in the limits digest.
- The step B1 statement above that four bases of one common directory need
  nine invocations no longer holds. It is now one location call, one listing
  and at most four history reads, and none after the first poll.

### Accepted trade-offs

- Any change to the association input (for example a phase change of an
  unrelated Task) hides runtime values until the next association, at most
  one `COCKPIT_OBSERVE_INTERVAL` for tmux.
- A stat or Git call that never returns holds a worker slot. With all
  `COCKPIT_ASSOC_WORKERS` slots held, polls report `association_busy`.
- tmux shows a pane's previous association, labelled as before, during
  `association_busy` or `association_timeout` while its cwd is unchanged.

### Checks in the worktree

`node --check crates/rrx/src/cockpit/assets/cockpit.js` and `git diff
--check` passed. No Rust toolchain was available, so formatting, build,
clippy and tests are for the host run.

### Host results after the round 1 fixes (base `fb0d14e2` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass after one `explicit_auto_deref` correction by the orchestrator |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 183 passed, 0 failed, 7 ignored (the same 7 tests that need real tmux or the macOS GUI) |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

The mutation runs and the full `scripts/local-ci.sh` run are pending.

## Round 2 rebuild

Base `f6ad8867`. Round 1 and Sol's re-review found the same kinds of defect
each time: state carried across polls that goes stale or is lost, and work or
budgets shared between items. Point fixes moved the hole. The association is
rebuilt on these rules:

1. No association state across polls. The root-commit cache, the per-terminal
   kept probe and tmux's kept previous result are gone. Each poll computes
   from scratch, with one `rev-list` per distinct `(common_dir, base)`. A
   probe is compared only with a key a binding stores.
2. One snapshot per overview. The sweep builds each `/api/overview` reply,
   terminal rows included, from one snapshot and its epoch.
3. Branch without Git: from the worktree's own `<git_dir>/HEAD` file.
4. The mode is read in the same guarded tmux command as the visible-screen
   capture, and `pane_in_mode` is a count.
5. In-flight work is deduplicated by working directory as well as by Task
   path. A poll that cannot finish leaves no older value.
6. Worktrees are identified in the page by a server-side `worktree_id` from
   their root's device and inode, never by path.
7. Git runs only for a working directory inside a Registered Project root.
8. The projection carries a Task completeness flag.

### Findings

| Finding | Real | Rule | Change | Test | Mutation that must fail it |
| --- | --- | --- | --- | --- | --- |
| Sol r2 M1 (cache hides a changed history) | Yes. `RootCache` returned the set for `(common_dir, OID)` without Git, so a shallow boundary change under the same OID kept the old match. | 1 | `RootCache` and `COCKPIT_ROOT_CACHE` removed. `rev-list` runs in every poll, once per `(common_dir, base)`. | `t_attr_reads_the_base_history_in_every_poll`: same OID, `.git/shallow` added then removed: inferred, `unregistered`, inferred. `t_attr_classifies_two_projects_and_three_worktrees_in_one_poll`: 2 Projects, 3 working directories (4 terminals) in 5 invocations, twice. | Remember root sets across polls; read a history again per worktree; probe one directory twice. |
| Sol r2 M2 (two snapshots in one overview) | Yes. `http.rs` read the epoch with one request and built the page with another. | 2 | The page request carries a closure that builds the terminal rows. The sweep calls it with the `Current` of the snapshot it pages, then builds the page, in one step. `association_current` remains for Discover only. | `t_attr_overview_page_and_terminal_rows_share_one_snapshot` (projection): association from epoch E, rrxd fails, then the page: the terminal row shows `unknown (rrxd_unreachable)` for Project and worktree Tasks. | Build the rows with an epoch read before the page request, or with `Current::default()`. |
| Sol r2 M3 (comparison base lost or overwritten) | Yes. With an empty projection, `0 == 0` made a probe `verified` and it replaced the kept key; a timed-out worker could still merge. | 1 | No per-terminal history. `Probe::key(project)` gives the key a binding stores; `Probe::check(stored, project)` returns `Same`, `Moved`, `Mismatch` or `Unverified`. Polls never change a stored key, so H1 → rrxd down → H2 is a `Mismatch` against the stored H1, and a probe without that history is `Unverified`. | `t_attr_checks_a_probe_against_a_stored_key`: same, main worktree (`Moved`), `git worktree move` (`Moved`), location only (`Unverified`), base replaced (`Mismatch`). | Compare paths only; treat an unread history as unchanged; miss a physical move. |
| Sol r2 M4 (same branch in two worktrees) | Yes. `%(worktreepath)` names one worktree per ref. | 3 | `for-each-ref` removed. The branch is read from `<git_dir>/HEAD`, bounded to one branch name: `ref: refs/heads/<name>` gives the name; anything else is `unknown (worktree_head_not_a_branch)` for the branch only. | `t_attr_branch_comes_from_each_worktree_head_file`: detached (branch unknown, Project and location kept), `switch --ignore-other-worktrees` (both worktrees `task-branch`), orphan (`unborn`, Project and location kept). | Take the branch from a one-path-per-ref listing; read HEAD in the location call; accept a detached HEAD as a branch. |
| Sol r2 M5 (mode count, mode entered after the listing) | Yes. `flag()` accepted only `0`/`1`, so `2` failed the whole listing; the capture was a separate command. `snapshot::parse` used the same `flag()` for `pane_in_mode` (same class, also fixed). | 4 | `identity::in_mode` reads a count (non-zero = in a mode). A non-number makes `Row.in_mode` `None` for that pane only. The visible-screen template is now `display-message -t <pane> -p '#{pane_in_mode}' ; capture-pane -p -t <pane>` inside the existing guard; `visible_screen` discards a capture whose first line is non-zero and fails one whose line is not a number (`tail_unavailable`). | `t_infer_skips_a_pane_in_a_mode`: count 2 with another pane listed, mode entered between listing and capture, non-number mode on one pane, then no mode. `t_tmux_cmdset` pins the template. | Accept only `1`; infer from a capture whose mode line is non-zero; fail other panes on a bad mode; drop the mode read or move it to another command. |
| Sol r2 M6 (one stuck directory fills the workers; tmux showed old values) | Yes. Only Task paths were deduplicated; tmux kept previous results on `association_busy`/`timeout`. | 5 | One in-flight path set covers working directories (Git location, `canonicalize`, `metadata`, HEAD read) and Task paths. A directory in it gives its terminals `unknown (association_busy)`. tmux clears every association when a poll does not finish. | `t_assoc_skips_a_working_directory_still_probed_by_another_worker`; `overview_shows_the_reason_of_an_unfinished_association_poll` (tmux); `t_assoc_slow_path_does_not_stop_later_associations` kept. | Deduplicate by Task path only; keep previous associations on failure; wait without a deadline. |
| Sol r2 M7 (grouping and navigation by path) | Yes. The page grouped terminals by `[project, worktree]` Sources and sent the operator to Tasks grouped by path string; cut details made terminals share a group and hid the later terminal's `ambiguous`. | 6 | `worktree_id` (`<dev>.<ino>` in hex) on every probed terminal, kept in the summary. Worktree rows are keyed by it and reserved first with the count; then upgraded to the full list, else to `task_ids` (`listed_by_task_id`), else they keep `overview_byte_limit`. The page groups by `worktree_id`, shows each terminal's own `worktree tasks` field, and describes Task IDs from the paged Goals and Tasks overview by ID. | `overview_keeps_every_row_and_the_ambiguity_of_a_large_worktree` (tmux): 2048 candidates listed by ID, 8192 by count, both terminals keep `ambiguous`, the count and the row's `worktree_id`. `t_attr_uses_projected_worktree_candidates_without_linking_the_terminal`: a symlink-alias Task path and the worktree path are both candidates of one row whose `worktree_id` equals the terminal's. | Key the row by path; drop the identity or count from the summary; skip the ID list. The page code was checked with `node --check` only; no automated JS test exists. |
| Opus M1 (Ghostty OSC 7 directory as a Git input) | Yes. `Discovery::associate` passed `working_directory` unchecked. | 7 | `Projection::inside_root`: absolute, only root and normal components, component prefix of a Registered Project's canonical `root` (not `/`), before any filesystem or Git call. Outside: `unregistered`, or `unknown (projects_incomplete)`; worktree and branch `unknown (outside_project_roots)`. `assoc::Project` carries the projected `root`. | `t_assoc_runs_no_git_outside_project_roots`: `/net/...`, a sibling directory, `<root>/../home`, `<root>2` and a relative path start no Git child (`GitPoll::started() == 0`); inside the root starts 2. | Drop the root check; check after the location call; accept `..`; compare as a string prefix. |
| Opus M3 (missing Task rows) | Yes. Skipped rows left no mark. | 8 | `Projection::tasks_complete` is false when the Projects scope is not whole, a readable Project's Goals or a Goal's Tasks scope is unread, truncated or invalidated, or a Task row or its location is withheld or invalidated. Then worktree Tasks are `unknown (tasks_incomplete)`. | `t_attr_projection_marks_skipped_task_rows` (projection); the `tasks_incomplete` case of `t_attr_uses_projected_worktree_candidates_without_linking_the_terminal`. | Keep the flag on a withheld row, a withheld location or an unread Goal; ignore the flag. |
| Opus L1 (repository programs and fetches untested) | Verification gap, confirmed. | — | `GIT_CONFIG_GLOBAL=/dev/null` added. The master design states the minimum Git version and what the probe relies on. | `t_git_probe_runs_no_repository_program_and_fetches_nothing`: `core.fsmonitor` and `core.hooksPath` hooks pointing at a marker program, a partial clone whose promisor remote is an `ext::` command that writes the marker, and a missing base commit: the history is `unknown` and no marker appears. `t_git_env_is_only_the_fixed_environment` pins the environment. | Drop `GIT_ALLOW_PROTOCOL=` and `GIT_NO_LAZY_FETCH`; probe with a command that reads the index or runs hooks. |
| Opus L4 (record wording) | Yes. | — | The ignored tests are named, and the planned host verification is no longer stated as done. | — | — |
| Opus nit (`sourceText` with non-array `candidates`) | Partly. At `f6ad8867` `sourceText` already checked `Array.isArray`; a `null` candidate still reached the formatter, and the phase formatter read `.value` of it. | — | `null` candidates print `unknown`; the phase and Task formatters accept non-objects. | `node --check` only. | — |

`branch_names_reach_git_only_when_valid` covers the Rust check of base
names, which replaces both `git check-ref-format` and the round 1 refname
comparison. Removed tests: `t_attr_rederives_moved_and_mismatched_keys` and
`t_attr_compares_with_the_last_verified_key_across_failures` (per-terminal
history no longer exists; replaced by `t_attr_checks_a_probe_against_a_stored_key`)
and `t_attr_unborn_branch_keeps_the_location_and_project` (folded into
`t_attr_branch_comes_from_each_worktree_head_file`). Every new test names its
mutation in a comment beside it.

### Corrections of the frozen design

- §8.2: the probe is one `rev-parse` location call per working directory and
  one `rev-list --max-parents=0 refs/heads/<base> --` per `(common_dir, base)`
  in each poll, with nothing cached between polls. The base name is checked
  against the `check-ref-format` branch rules in Rust. The branch comes from
  `<git_dir>/HEAD`. Git runs only inside a Registered Project root. The Git
  child also gets `GIT_CONFIG_GLOBAL=/dev/null`. The cockpit needs Git 2.35.2
  or later. The round 1 corrections about `for-each-ref`,
  `%(worktreepath)` and the root-commit cache no longer apply.
- §8.1 and RC1: a matched worktree has a `worktree_id`. A worktree row lists
  candidate fields, else candidate Task IDs, else its count with
  `overview_byte_limit`. Each terminal shows its own worktree Task source.
  `moved` and `mismatch` compare a probe with a binding's stored key.
- §8.4 and §10.7: the visible-screen template reads `#{pane_in_mode}` with
  `display-message` before `capture-pane` in the same guarded command.
  `pane_in_mode` is a count in the pane list, the visible-screen reply and
  the snapshot.
- §6.4: the sweep builds each overview's terminal rows from the snapshot of
  its page.
- §12.2, §12.3 and §17: a Ghostty working directory is set by terminal output
  (OSC 7). It is a Git input only inside a Registered Project root.
- §15: `COCKPIT_ROOT_CACHE` and `COCKPIT_ASSOC_KEPT` are removed, which
  changes the limits digest.

### Accepted limits

- Any change to the association input hides runtime values until the first
  association computed from the current input; no time bound is claimed
  (Sol r2 Low).
- A Git or filesystem call that never returns holds one worker per stuck
  directory or Task path. With `COCKPIT_ASSOC_WORKERS` stuck, every poll
  reports `association_busy`.
- One skipped Task row anywhere makes every worktree's Tasks `unknown
  (tasks_incomplete)`.
- A worktree outside its Project's root is `unregistered`. A symlink inside a
  root is followed by Git.
- A worktree whose candidate Task IDs exceed the reply's terminal budget
  (about 3000 Tasks in one worktree) shows only the count.
- A Task listed by ID that is outside the overview pages read shows its ID
  only.
- Without a cache, every poll reads each base history once; a large history
  can reach `COCKPIT_GIT_TIMEOUT` and show `unknown`.
- The per-terminal 16 KiB cap still has no test that fails when it is
  replaced by the remaining budget (Sol r2 Low, follow-up).

### Checks in the worktree

`node --check crates/rrx/src/cockpit/assets/cockpit.js` and `git diff
--check` were run in the worktree. No Rust toolchain or `rustfmt` was
available, so formatting, build, clippy, the tests and the mutation runs are
for the host run.

### Host results after the round 2 rebuild (base `f6ad8867` plus the rebuild diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass after `cargo fmt` |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass after orchestrator corrections (two visibility narrowings to `pub(in crate::cockpit)`, three `explicit_auto_deref`, two `cloned_ref_to_slice_refs`) |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 190 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

The mutation runs and the full `scripts/local-ci.sh` run are pending.

## Round 3 fixes

Base: `c9fa07c4`. Review: `.rrx/i122b/b1-r3-sol.md`. This ends the base
review rounds, so only the three findings about acceptance or data below
are fixed. The six rules of the round 2 rebuild are kept: no association
state across polls, one snapshot per overview, branch from the HEAD file,
mode check in the capture command, in-flight work deduplicated by working
directory, worktree identity from `(dev, ino)`. Sol r3 M2 (the history read
after the working directory claim is released) and the two Lows go to a
follow-up Issue unchanged.

### Findings

| Finding | Real | Change | Test | Mutation that must fail it |
| --- | --- | --- | --- | --- |
| Sol r3 M1 (data: a missing base branch completed to another ref) | Yes. `roots` gave `rev-list` the revision `refs/heads/<base>`; Git's revision lookup tries `refs/tags/refs/heads/<base>` among other completions when the branch is missing. | `GitPoll::roots` reads the branch only as the exact ref (`show-ref --verify --hash refs/heads/<base>`), checks that the reply is one object ID, then runs `rev-list --max-parents=0 <object ID> --`. It needs two invocations and does not start the first unless both fit the poll budget. No cap is raised. | `t_attr_reads_the_base_only_as_the_exact_branch`: a Project with base `gone` is inferred; after `branch -D gone` and `update-ref refs/tags/refs/heads/gone <same commit>` it is `unknown (git_history_unavailable)`. `t_attr_classifies_two_projects_and_three_worktrees_in_one_poll` now runs in a budget of 7 (3 locations + 2 × 2), within `COCKPIT_GIT_PROBES_PER_POLL` = 8, twice. `t_assoc_runs_no_git_outside_project_roots` counts 3 Git children inside a root. | Pass `refs/heads/<base>` (or `rev-parse --verify refs/heads/<base>`) as the revision again. |
| Sol r3 M3 (acceptance, RC1: crowded reply loses a two-candidate list) | Yes. After the count rows, every terminal detail took the budget before any row got its Task IDs, so a later row stayed at its count. A row that did not fit at all left its terminals pointing to `listed_on_worktree_row` with no row. | `assoc::details` takes the budget in this order after the terminal base rows: every row's count, every row's Task IDs, terminal details, then each row's candidate fields. A terminal whose worktree got no row names `overview_byte_limit` with its count instead of `listed_on_worktree_row` (a shorter value than the summary already reserved). The stated bound is unchanged: one worktree's Task IDs exceeding what is left of the page. | `t_attr_reserves_every_worktree_task_id_list_before_terminal_details`: three two-candidate worktrees (ours with a Task at a symlink alias and one at the real path), five terminals (one in the main worktree), and a budget of exactly every row's Task ID form. Every row is `listed_by_task_id`, ours keeps `ambiguous`, count 2 and both Task IDs under the terminal's `worktree_id`, no terminal detail is taken, and every terminal naming `listed_on_worktree_row` finds its row. With a budget of 0 no row is sent and no terminal names `listed_on_worktree_row`. | Take terminal details (or another row's candidate fields) before every row's Task IDs; keep `listed_on_worktree_row` on a terminal whose row did not fit. |
| Sol r3 M4 (data: Discover candidates joined with an earlier overview) | Yes. `discoverGhostty` passed its rows to `associationGroup`, whose `taskIdText` described each Task ID from `overview.tasks` of the last overview and labelled it runtime. | `taskIdText` and `associationGroup` take the Tasks of the reply that carried the rows as a parameter and read no page state. The tmux overview passes the Tasks of the same overview read; `discoverGhostty` passes `null`, so a Discover candidate listed by ID shows `Task <id> · details not in this reply`. Candidates with fields (`runtime` or the full list) come from the Discover reply itself, which the server builds from one projection. | `t_discover_candidates_join_no_other_reply` (browser asset test): the code of `discoverGhostty`, `associationGroup` and `taskIdText` (comments and literals removed) names no `overview`, and Discover calls `associationGroup(…, worktrees, null)`. | Read `overview.tasks` in `taskIdText` or `associationGroup`, or pass it from `discoverGhostty`. No behavioural JS test exists; the page was checked with `node --check` only. |

### Checks in the worktree

`node --check crates/rrx/src/cockpit/assets/cockpit.js` and `git diff
--check` pass in the worktree. Neither `cargo` nor `rustfmt` can run here, so
formatting, build, clippy, the tests, the mutation runs and the Git ref
behaviour the new M1 test relies on are for the host run.

### Host results after the round 3 fixes (base `c9fa07c4` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass after `cargo fmt` |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 193 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

## Round 3 security fix

Base `4484e6ea`. Opus security re-review findings L-1 and L-2.

- **L-1 confirmed.** The component check accepted a reported working
  directory through a symlink under a Registered Project root. The location
  probe could resolve a worktree outside every root, and the cockpit would
  read its HEAD and report an inferred worktree path and ID. The worker now
  applies the same component check to the canonical worktree root immediately
  after the location probe. A root outside every Registered Project root
  takes the existing `outside_project_roots` path before the HEAD or history
  reads. The master design records that the location probe can still trigger
  an automount through an existing outward symlink.
- **Test.** `t_assoc_rejects_a_symlink_to_a_worktree_outside_project_roots`
  points a symlink inside a Registered Project root at a separate repository
  outside it. It checks that the HEAD read count stays at zero for that
  probe, Project is `unregistered`, worktree and branch are
  `unknown (outside_project_roots)`, and the reply omits `worktree_id`.
  Removing the check after the location probe must make the test fail by
  allowing the HEAD read.
- **L-2 confirmed.** Each poll reads base history once per `(common_dir, base)`
  when the Git budget allows. The master design now records that a history
  that keeps reaching the Git deadline leaves the Project
  `unknown (git_history_unavailable)`.

The host run still needs to build and test the change and run the regression
with the post-location check removed to verify the mutation fails.

### Host results after the round 3 security fix (base `4484e6ea` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 194 passed, 0 failed, 7 ignored |

## Round 4 fixes

Base `75523052`. Review: `.rrx/i122b/b1-r4-sol.md`. Both Mediums repeat
kinds from earlier rounds, so each is closed in one place by construction
instead of with another special case. The six rules of the round 2 rebuild
are kept. The path checks are unchanged; Opus r3 L-A is handled separately.

| Finding | Real | Change | Test | Mutation that must fail it |
| --- | --- | --- | --- | --- |
| Sol r4 M1 (data: a branch that differs only in case is read as the base) | Yes. `GitPoll::roots` read the tip with `show-ref --verify --hash refs/heads/<base>` and checked only the OID's form. On a case-insensitive filesystem Git opens the loose ref file of another case for the requested name. | The tip is read with `for-each-ref --format=%(refname)%00%(objectname) refs/heads/<base>`, which lists stored names. `exact_ref` accepts exactly one line whose name is byte for byte `refs/heads/<base>` with a valid OID; anything else (no line, another name, a duplicate, a listing over one line's bytes) is `unknown (git_history_unavailable)`. `rev-list --max-parents=0 <OID> --` follows as before. Still two invocations per `(common_dir, base)`: two Projects with three worktrees take 3 + 2 × 2 = 7, within `COCKPIT_GIT_PROBES_PER_POLL` = 8 (`t_attr_classifies_two_projects_and_three_worktrees_in_one_poll` unchanged); one directory inside a root takes 3 (`t_assoc_runs_no_git_outside_project_roots` unchanged). | `t_attr_does_not_read_a_branch_that_differs_only_in_case`: base `gone`, only `refs/heads/GONE` and the tag `refs/tags/refs/heads/gone` at the registered history: `unknown (git_history_unavailable)`; control with `refs/heads/gone`: inferred. `t_attr_reads_the_base_only_as_the_exact_branch` kept. | Read the base by name with `show-ref --verify` (or `rev-parse --verify`) again. It fails only on a case-insensitive filesystem, as on this Mac. |
| Sol r4 M3 (acceptance, RC1: count rows push out a list that fits) | Yes. `details` reserved every worktree's count row before any Task ID upgrade, so with room for one list plus the other counts but the upgrades taken after all counts, no list was sent. | One pass over the worktrees in ascending size of their row with Task IDs (then `worktree_id`): each reserves that row whole if it fits, else its count row if it fits, else nothing (its terminals name `overview_byte_limit`). Terminal details come after all worktree rows, and candidate fields replace Task IDs only on rows that carry them. Rows are returned in `worktree_id` order. Because lists are tried smallest first, once one does not fit no later one does, so count rows are reserved only after every list that fits. A list can still be cut when smaller lists before it use the room (stated in the master design). | `t_attr_reserves_each_worktree_row_whole_in_one_pass`: three two-candidate worktrees, ours (short path, a Task at a symlink alias and one at the real path) has the smallest list. Budget = our list + one count row + the other count row less one byte. Ours keeps `ambiguous`, count 2, its path and both Task IDs; one crowd keeps its count; the third has no row and its terminal names `overview_byte_limit`; every `listed_on_worktree_row` terminal finds its row. | Reserve every count row before any Task ID list (the round 3 order): three count rows, no list. Also caught when a crowd's `worktree_id` sorts before ours (crowds are created first): take rows in `worktree_id` order instead of list size. |

Master design updated: the base ref read and the worktree row budget order
in «Cockpit worktree association and terminal state», and the stated bound
on a cut list.

### Checks in the worktree

`git diff --check` was run in the worktree. Neither `cargo` nor `rustfmt` can
run here, so formatting, build, clippy, the tests and the mutation runs are
for the host run.

### Host results after the round 4 fixes (base `75523052` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 196 passed, 0 failed, 7 ignored |

## Round 4 security fix

Base `07a2ec38`. Opus security re-review finding L-A in `.rrx/i122b/b1-r3-opus.md`.

- **L-A confirmed.** A gitfile in a Registered Project root can resolve to
  a worktree root inside the registered root and a Git directory outside it.
  The old post-probe check accepted the worktree root and then read HEAD from
  the external Git directory, potentially reporting its branch name.
- **Change.** `Projection::allows_location` checks all three canonical
  paths at once immediately after the location probe. The worktree root
  must be inside a Registered Project root. Both Git directories must be
  inside registered roots or the common Git directory must match a Registered
  Project's stored `repository.common_dir`. Rejection returns
  `outside_project_roots` before further filesystem access or HEAD and
  history reads and omits the worktree path and ID. The master design also
  records the probe's three `canonicalize` calls and one worktree root `stat`
  before the check (Nit-4).

| Regression | What it checks | Mutation that must fail it |
| --- | --- | --- |
| `t_assoc_rejects_a_gitfile_pointing_outside_project_roots` | A gitfile points to an external repository. The probe returns `unknown (outside_project_roots)` for branch and worktree, omits `worktree_id`, and leaves `HEAD_READS` unchanged. The test repeats with an in-root common directory distinct from the registered one to isolate the Git directory check. | Drop the `git_dir` check. The second probe reaches the HEAD read. |
| `t_assoc_accepts_a_registered_separate_git_dir` | A Project with a registered common Git directory outside its root still yields the inferred Project and branch. | Drop the registered common-directory equality allowance. |
| `t_assoc_rejects_a_symlink_to_a_worktree_outside_project_roots` | The existing L-1 regression now points at an external linked worktree with Git metadata inside the registered root to isolate the worktree root check. | Drop the `location.root` check. |

`git diff --check` and `rustfmt --edition 2024 --check` on the two modified
Rust files passed in the worktree. The build, clippy, the regressions and
their mutations, full local CI, and the final security re-review are pending
on the host.

### Host results after the round 4 security fix (base `07a2ec38` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | first run at load average 13 to 25: 195 passed, 3 failed (`git_poll_limits_child_invocations`, `t_assoc_accepts_a_registered_separate_git_dir`, `t_attr_checks_a_probe_against_a_stored_key`, each a Git probe returning nothing); `cockpit::assoc` alone with `--test-threads=1` at load average 6: 23 passed; full rerun at load average 11: 198 passed, 0 failed, 7 ignored |

The three failures are the Git probe deadline expiring under machine load, not
a defect of the change. Tests that run the fixed Git binary under the product
deadline are load-sensitive; this is recorded as a follow-up test-robustness item.

### Step B1 mutations observed at `41a79a68`

Each mutation was inserted alone in the product code before `#[cfg(test)]`,
the listed tests ran with `cargo test --locked -p rrx --lib -- --exact
--test-threads=1`, and the original bytes were restored and compared. The
unmutated baseline of all listed tests passed first (15 s). Mutation 16 had a
300-second limit in case the test never finished; it failed within 52 s.

| # | Mutation | Tests | Result |
| --- | --- | --- | --- |
| 1 | Drop the first root check before Git (`probe`) | `t_assoc_runs_no_git_outside_project_roots` | detected |
| 2 | Drop the `location.root` check in `allows_location` | `t_assoc_rejects_a_symlink_to_a_worktree_outside_project_roots` | detected |
| 3 | Drop the `git_dir` check in `allows_location` | `t_assoc_rejects_a_gitfile_pointing_outside_project_roots` | detected |
| 4 | Drop the registered `common_dir` equality allowance | `t_assoc_accepts_a_registered_separate_git_dir` | detected |
| 5 | Accept a `..` component in `inside_root` | `t_assoc_runs_no_git_outside_project_roots` | detected |
| 6 | Compare roots as string prefixes | `t_assoc_runs_no_git_outside_project_roots` | detected |
| 7 | Drop `GIT_ALLOW_PROTOCOL=` from the Git child | `t_git_probe_runs_no_repository_program_and_fetches_nothing` | **survived** |
| 8 | Drop `GIT_NO_LAZY_FETCH` from the Git child | same | **survived** |
| 8b | Drop both | same | **survived** (no marker file created) |
| 9 | Drop the byte-exact base ref name comparison | `t_attr_does_not_read_a_branch_that_differs_only_in_case`, `t_attr_reads_the_base_only_as_the_exact_branch` | **survived** |
| 10 | Reserve every count row before any Task ID list | `t_attr_reserves_each_worktree_row_whole_in_one_pass`, `t_attr_reserves_every_worktree_task_id_list_before_terminal_details` | detected (the one-pass test) |
| 11 | Accept an association from another projection epoch | `t_attr_drops_values_from_a_projection_that_is_no_longer_current`, `cockpit::projection::tests::t_attr_overview_page_and_terminal_rows_share_one_snapshot` | detected (both) |
| 12 | Tail and infer from a pane in a mode (the list filter and the capture's own mode line) | `cockpit::tmux::tests::t_infer_skips_a_pane_in_a_mode` | detected |
| 13 | Ignore `tasks_complete` | `t_attr_uses_projected_worktree_candidates_without_linking_the_terminal` | detected |
| 14 | Join Ghostty Discover candidates with `overview.tasks` (JS) | `cockpit::server::tests::browser::t_discover_candidates_join_no_other_reply` | detected |
| 15 | Follow a symlinked `HEAD` file (`metadata` instead of `symlink_metadata`) | `t_attr_branch_comes_from_each_worktree_head_file` | **survived** |
| 16 | Wait for the association worker without `COCKPIT_ASSOC_TIMEOUT` | `t_assoc_slow_path_does_not_stop_later_associations` | detected |

Summary: 18 mutations, 13 detected, 5 survived, no anchor mismatch.

Survivors, all test gaps (none is an equivalent mutation), recorded as
follow-up items:

- **7, 8, 8b.** The fixture never reaches the path the two variables guard.
  The probe runs only `rev-parse`, `for-each-ref` and `rev-list`; `rev-list`
  does not lazily fetch a missing object, and none of these runs fsmonitor or
  hooks, so the marker is not created even with both variables removed. The
  variables remain defence in depth for the current argv, and the test does
  not prove them. A test that proves them needs a Git command of the probe
  that would fetch (none today) or a direct check of the child environment
  (T-GIT-ENV already pins the variables).
- **9.** `for-each-ref refs/heads/<base>` itself lists no name that differs
  only in case or is a tag, so the Rust byte comparison is not exercised. A
  ref below the pattern (`refs/heads/<base>/child` with the same history and
  no `refs/heads/<base>`) would exercise it.
- **15.** No test puts a symlink at `<git_dir>/HEAD`.

### Follow-up on the surviving environment mutations (orchestrator, `d6d80332`)

Mutations 7 and 8 (drop `GIT_ALLOW_PROTOCOL=` / `GIT_NO_LAZY_FETCH=1` from the Git child) survive the
marker-file test because the probe argv (`rev-parse`, `for-each-ref`, `rev-list` on a present
OID) never reaches a fetch or a repository program. Each mutation was applied by hand and
`cargo test --locked -p rrx --lib -- --exact cockpit::assoc::tests::t_git_env_is_only_the_fixed_environment`
was run: both made T-GIT-ENV fail (it compares the child environment as an exact map). The
file was restored and `git status` was clean afterwards.

- T-GIT-ENV guards that the two variables are always present.
- The marker-file test guards that no repository program runs and nothing is fetched for the
  current argv. The two variables are defence in depth for argv the probe does not use.
- Mutation 9 (byte-exact ref name) and mutation 15 (HEAD symlink refusal) have no detecting
  test; both are recorded as follow-up test gaps.

## Step B2

The overview and Ghostty Discover display process-local eight-character
candidate codes. The same-UID cockpit socket supports interactive
`rrx cockpit bind` and `rrx cockpit unbind`. Each confirmation prints the
read preimage and its SHA-256 digest. After `y` the cockpit repeats the
projection, binding and native observations and sends the displayed CAS
versions only if the digest and service identity still match.

The display joins Live bindings to keys computed from raw adapter
observations. A verifying binding supplies terminal Goal and Issue. Task
and Phase come from projected Tasks of that Project and Goal at the observed
root. Moved, mismatched, replaced and unobserved bindings display as stale
with the available previous and current worktree values. The browser shows
the target comparison result and keeps native target identifiers private.
Ghostty refreshes this information on Discover.

The confirmation ends at the final native observation. The
`T-BIND-CONFIRM` fixture changes facts before that observation returns and
asserts that the write is never invoked. R5-M11 still has a race from that
return through the rrxd transaction. An external terminal or filesystem
change in this interval can occur before a Clear commits. rrxd checks the
stored binding preimage and Project and Goal versions. This boundary also
applies to the terminal and worktree sampled for a Set.

`CockpitProjects` omits Removed Projects. A binding whose Project has been
removed therefore cannot be cleared by the cockpit CLI, which requires the
projected version for its confirmation. An unadmitted tmux socket that is
still present, or a live Ghostty generation without a successful Discover,
also leaves the target unverified. The cockpit aborts these confirmations.

| Test | Property | Mutation that must fail |
| --- | --- | --- |
| `candidate_codes_name_one_target_until_the_original_expiry` | Codes are base32, resolve to one identity in one registry, keep the original deadline and skip an expired collision. | Issue a constant/non-base32 code, extend expiry on redisplay, reuse a code after expiry, or share registries. |
| `t_bind_confirm_changes_send_no_write_and_keep_the_preimage` | Bind and Unbind reject changed target, worktree, Project version or Goal version after confirmation and leave the fake record untouched. | Skip the reread, omit a compared field, or send before the comparison. |
| `t_unbind_confirm_gone_twice_sends_the_printed_clear` | Two gone observations reach the Clear send path with the displayed preimage. | Refuse gone, omit it from the text, or change Clear's CAS fields. |
| `t_bind_confirm_unchanged_sends_the_printed_set` | A stable confirmation sends Set with its displayed target, worktree, record, versions and Issue. | Drop the current binding or change a displayed Set field. |
| `unbind_socket_rechecks_and_clears_a_gone_terminal` | A Project version change in the private socket flow sends zero Clears to the real Store endpoint. Reconfirming a gone terminal clears the same row once. | Bypass the socket flow's re-read, use obsolete versions, or fail to Clear a gone target. |
| `t_attr_live_binding_verifies_the_observed_target_and_worktree` | A Live binding attributes Goal and Issue and selects Tasks in its scope. A move or reused slot is stale. Native identity values stay private. | Confirm a moved or reused target, drop Project/Goal filtering, or serialize the raw tmux identity to the browser. |
| `binding_observes_canonical_tmux_identity_through_admission` | The target key normalizes numeric IDs. Native re-observation uses an admitted socket and returns a fresh cwd or gone. | Distinguish padded IDs, use a saved socket as a connection target, accept a missing identity or reuse an old cwd. |
| `binding_observes_ghostty_through_a_fresh_checked_list` | Re-observation requires Discover and invokes List with the current pid. A generation change discards the list. | Pass saved target fields to the script, skip Discover, or omit the post-list generation check. |
| `binding_confirmation_requires_terminal_y_and_the_displayed_digest` | The CLI requires terminal stdin and stderr, prints the checked digest, and accepts only `y`. | Accept piped stdin, hidden stderr or a different answer, or skip digest checking or display. |
| `binding_socket_requires_same_uid_on_both_ends` | Same-UID traffic reaches the candidate lookup, a simulated foreign UID is refused at each boundary, and a wider socket mode is refused. | Omit a peer check, accept the foreign UID or allow a socket wider than 0600. |
| `binding_mutations_have_no_http_routes` | Authenticated POSTs to the binding mutation paths return 404. | Route one of the tested paths to a binding mutation handler. |

Worktree checks passed for Rust formatting, JavaScript syntax, diff
whitespace, and a JavaScript smoke check of candidate rendering, stale
worktree values and full-width binding versions.

host results: pending

Browser verification: NOT RUN.

### Step B2 host results (base `df997bb0` plus the step B2 diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass after orchestrator corrections (`overview_at` limited to tests, a type alias for the checked socket directory) |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd` | 228 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

The mutation runs, the full `scripts/local-ci.sh` run and the headed browser check are pending.

## Step B2 round 1 fixes

Base `3a34ccd1`. The rule for this round is that no conclusion is shown or
acted on without positive evidence. Sol's eight Medium findings
(`.rrx/i122c/b2-r1-sol.md`) and Opus L-3 (`.rrx/i122c/b2-r1-opus.md`, the
same as Sol M5) were each confirmed in the code before the fix. Opus L-1,
L-2 and T-1 are left for a separate run. The six B1 rules are kept: no
association state across polls, one projection snapshot per overview, the
branch from the HEAD file, the mode check in the capture command, in-flight
work deduplicated by cwd, and worktree identity from `(dev, ino)`.

| Finding | Confirmed in the code | Fix |
| --- | --- | --- |
| M1 | `binding_key` returned `Option`; Unbind printed the bare word `unknown`. | The confirmation carries the WorktreeKey or `{unknown, reported_cwd, cwd}`, where `cwd` is the canonical path or why it could not be resolved. The cockpit canonicalizes only inside a Registered root, under the in-flight claim. |
| M2 | `CockpitProjects` omits Removed Projects, so their Live bindings could not be cleared; a tmux socket file left after its server ended counted as present. | `ProjectRemove` soft-clears the Project's Live bindings with a version bump in the same transaction. A remaining socket file is gone only when a connect proves no server answers. |
| M3 | `executable(pid).ok()?` dropped an unreadable Ghostty PID, so the target read as gone. | Re-observation asks whether the stored generation is still present; an unreadable PID refuses as `target_unreadable`. |
| M4 / L-3 | The page set an expired row's binding to `null`; a failed Discover dropped the list. | An expired or refused row shows its binding `stale` with the reason, or `unknown` when it had none. A busy or rate-limited Discover redraws the last Ghostty list that way; the expiry timer also redraws the Ghostty list. |
| M5 | A failed List published an empty index; a commit emptied every row. | A failed or partial List keeps the last complete rows, marked unavailable (`unknown`). A commit marks only its target `unknown (binding_changed)`. |
| M6 | `Control` built its own `Classifier`. | `serve` hands the local socket's classifier to the overview, so the polls and the confirmations share one worker cap, in-flight set and Git home. |
| M7 | The summary dropped confirmed values; a full binding was reserved with the row. | The summary keeps confirmed Project, Goal and Issue. A terminal whose full association does not fit shows the Task IDs that fit. A brief binding is reserved with the row and the full view is an upgrade after every row and association detail. |
| M8 | The Issue went to the page as a JSON number. | Issue numbers are decimal strings in the stored and current values. |

| Test | Mutation that must make it fail |
| --- | --- |
| `project_remove_soft_clears_its_live_bindings_with_a_version_bump` (state) | Skip the clear in `put_project_checked`, clear on a refused removal, keep the version, clear another Project's row, or delete the row. |
| `unbind_clears_a_tmux_target_only_when_no_server_answers` (tmux) | Call a remaining socket file present without the connect check, call an answering socket gone, or send a tmux command to an unadmitted socket. Control: gone twice sends exactly one Clear. |
| `generation_present_needs_positive_evidence_of_absence` (Ghostty process) | Map an unreadable executable or identity to absent, or ignore uid, birth or executable. |
| `binding_gone_needs_the_stored_process_to_end` (Ghostty adapter) | Conclude gone from a scan without the stored process check, or treat an unreadable answer as gone. |
| `unbind_clears_a_ghostty_target_only_when_its_process_ended` (binding) | Clear while the stored process is unreadable; control: an ended process sends exactly one Clear. |
| `unbind_confirm_unknown_worktree_carries_the_observed_directory` (binding) | Print a bare `unknown`, drop the reported or canonical directory, or drop the typed reason. |
| `confirmations_share_the_terminal_polls_classifier` (binding) | Build a separate `Classifier` in `Control`, or not hand it to the overview. |
| `a_failed_read_or_a_commit_shows_unknown_never_none` (binding) | Start from a complete-looking index; empty the index on failure; show an unavailable row as none or stale; empty every row on a commit; let an older read replace a commit's mark; send the Issue as a number. |
| `t_attr_live_binding_verifies_the_observed_target_and_worktree` (assoc, extended) | Reduce a confirmed value in the summary; drop the Task ID fallback or keep more IDs than fit; send the Issue as a number. |
| `a_long_binding_detail_never_displaces_another_terminal_row` (tmux) | Put the full binding in the base row, or upgrade it when it does not fit. |
| `t_discover_candidates_join_no_other_reply` (browser, extended) | Draw an expired or refused Ghostty reply with its associations, or read the overview state while drawing Discover. |
| `t_binding_display_is_never_none_after_a_failed_or_expired_read` (browser) | Set an expired binding to `null`, draw an expired Ghostty binding as current, skip the redraw on busy or rate-limited replies or on expiry, or show an Issue that is not a decimal string. |

Existing tests adjusted for the new types: the assoc attribution test reads
`BindingView::full` and expects the Issue as a string; the Discover
rendering test checks `renderGhostty`.

Residual risks: `TerminalBindingList` scans cleared history too. If it keeps
exceeding its limits the display stays `unknown (binding_list_partial)`
rather than showing none; bounding that growth is a separate Issue. The
projected Task Issue (`TaskFields.issue`, overview `details.issue`) is still
a JSON number; it is outside the binding display and is a separate Issue.

### Checks in the worktree (round 1 fixes)

cargo, node and the browser were not run in the writing worktree. Formatting,
clippy, build, the tests above and the mutation runs are left to the
orchestrator on the host.

### Step B2 round 1 fix host results (base `3a34ccd1` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass after orchestrator corrections (a raw-string delimiter in a browser test, an unused `LocalSocket::directory`, one `explicit_auto_deref`) |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd state::runtime runtime::project_control project_remove` | 266 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

## Step B2 security fixes

Base `d594de19`. Code inspection confirmed Opus L-1, L-2 and T-1.

| Item | Finding and change | Regression test | Mutation that must fail |
| --- | --- | --- | --- |
| L-1 | The prompt passed through the browser's bidi and zero-width control ranges. The cockpit escapes them before hashing and the CLI checks for raw display controls before printing. | `binding_prompt_escapes_directional_control_in_path` checks the U+202E escape in the hashed text and distinguishes it from a literal escape in a path. `binding_confirmation_refuses_raw_display_controls` checks refusal before output or input even with a matching digest. | Remove U+202E from the prompt replacement, hash the text before escaping, or omit the CLI check. |
| L-2 | A matching `pane_dead` row counted as a live observation and could receive a candidate code. The guarded list treats that row as gone for re-observation. Overview keeps the pane row and treats it as ineligible to verify a binding or receive a candidate code. | `dead_tmux_pane_has_no_binding_observation_or_candidate` tries the live and exited versions of the same pane and checks both paths. | Remove the dead-row filter in re-observation or remove the dead-pane condition from the overview binding and candidate path. |
| T-1 | The HTTP key-path test exercised only rrxd projection rows. It now checks real tmux Overview and Ghostty Discover responses from fake native adapters. Each carries a pane or terminal with a binding and candidate code, plus an unobserved stale binding. The path checks cover both responses and the value checks look for native identity markers. | `t_private_browser_http_overview_of_populated_rows_has_approved_key_paths` exercises the new binding paths, verifies each fixture binding by ID and checks native identifier privacy. | Add an unapproved key inside a binding or leak a native identifier in an approved string field. Drop an attached binding, candidate code or stale binding from either response. |

On the worktree diff, Rust 1.91.1 formatting and `git diff --check` passed.
A source comparison found the same 81 code points in the CLI predicate
and browser `CONTROL` pattern. Cargo tests, the listed mutations and
`scripts/local-ci.sh` remain pending on the host.

Browser verification: NOT RUN.

### Step B2 security fix host results (base `d594de19` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd state::runtime runtime::project_control project_remove` | 269 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

## Step B2 round 2 fixes

Base `232308a0`. Sol's round 2 review (`.rrx/i122c/b2-r2-sol.md`) has seven
Mediums. M1, M4 and M7 were each confirmed in the code and fixed here. M2
does not apply: Store schema 18 has never been released, so no store holds
a removed Project's Live row from before the removal cleared it. M5 (a
Project removal between List pages) corrects itself on the next List, and
M6 (a duplicate history read for one cwd) is the existing step B1
follow-up; both go to a follow-up Issue. The round 1 rules and the step B1
rules are kept.

| Finding | Confirmed in the code | Fix |
| --- | --- | --- |
| M1 | `Classifier::binding_key` mapped a probe whose base history was not read to `{unknown, reported_cwd, cwd}`, dropping the root, Git directory, common directory and `(dev, ino)` that Git had returned. A worktree replaced at the same path kept the digest. | `BindingWorktree::Unknown` carries `git_location`: every location identity Git returned, or `not_returned`. A location that failed the Registered root checks is kept too (`Found::Outside` carries it). |
| M4 | `renderOverview` handed only `terminal`, `tmux_server`, `terminals_partial` and `worktree` rows to `renderTerminals`, so a closed pane's `terminal_binding` row never reached it. A failed Discover other than busy or rate limited (unreachable, unreadable reply, other refusals) set `ghosttyShown.value = null` and drew only the refusal's `stale_bindings`, which such a failure does not carry. | `renderOverview` passes `terminal_binding` rows on. A failed Discover that carries no `stale_bindings` redraws the last list with every binding `stale` or `unknown` for the failure's reason; a refusal that carries them replaces the list with those rows. |
| M7 | In `overview_with_bindings` each pane's candidate code was added before the pane row was appended, so it took budget before later pane rows and the closed panes' binding rows. | Pane rows are appended without codes; the closed panes' brief binding rows are reserved next; codes follow in a later pass, each issued only when its 28 bytes fit. A reserved closed-pane row becomes its full view at the end when the difference fits. |

| Test | Mutation that must make it fail |
| --- | --- |
| `unbind_refuses_a_same_path_worktree_swap_without_history` (binding) | `git_location: None` for a probe without base history in `binding_key`: the repository replaced at the same path prints the same text and the Clear goes out. Runs the real classifier and Git through the private socket; the control clears the same Live row at the same version. |
| `candidate_codes_never_displace_a_terminal_row_or_its_confirmed_values` (tmux) | Issue the code in the pane loop before `append`, or reserve the closed pane's binding row after the codes: at the exact fit found with a code-free registry, the first code pushes a row off. Control: with room left every pane gets a code. |
| `closed_pane_and_failed_discover_bindings_stay_on_the_page` (browser) | Drop `terminal_binding` from the kinds `renderOverview` passes on, stop drawing it in `renderTerminals`, or clear the Ghostty list on a failure without binding rows. |

Adjusted: `t_binding_display_is_never_none_after_a_failed_or_expired_read`
checks the new Discover failure call; `unbind_confirm_unknown_worktree_carries_the_observed_directory`
builds its values with `git_location: None`. `ghostty::Fixture::discover_token`
is visible to the binding tests, and the rrxd fixture gained `root` and
`git_init`.

Limit of the M4 test: the repository's tests have no JavaScript engine and
this round adds no dependency, so the browser test checks the served
script's data flow with string literals read (`code_with_strings`); it does
not run the page against a DOM. A DOM-level check of a closed tmux pane's
binding row and of a Ghostty Discover failure after a shown list is left to
a JavaScript smoke run or the headed browser check.

Same class, left unchanged: Ghostty Discover already issues codes after
every terminal's summary and brief binding, and no Ghostty terminal row is
ever dropped for budget. Its bindings of no shown terminal
(`stale_ghostty`) still take what is left after codes and details; they are
not reserved first as the tmux rows now are.

### Checks in the worktree (round 2 fixes)

cargo, node and the browser were not run in the writing worktree.
Formatting, clippy, build, the tests above and the mutation runs are left to
the orchestrator on the host.

Browser verification: NOT RUN.

### Step B2 round 2 fix host results (base `232308a0` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd state::runtime runtime::project_control project_remove` | 272 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

Sol round 2 Medium 2 (a removed Project with Live rows from before the removal clears them) does not apply: Store schema 18 has never been released, so no such Store exists. Medium 5 and Medium 6 are recorded as follow-ups.

## Step B2 round 3 fix

Base `051f8f66`. Sol's round 3 review (`.rrx/i122c/b2-r3-sol.md`) ends the
base review rounds with one Medium, M4. Only its Ghostty part is fixed
here; the round 1 and 2 fixes, one display state per binding and the step B1
rules are kept. The Low (check each location identity of the M1 prompt
separately) and the DOM-level check of a closed tmux pane's binding row go
to a follow-up Issue.

| Finding | Confirmed in the code | Fix |
| --- | --- | --- |
| M4 (Ghostty) | `discoverGhostty` set `ghosttyShown.value = null` and drew only the refusal's `stale_bindings` whenever a refusal carried them. A later network failure, unreadable reply or `429` then found no shown list and drew an empty one. `stale_ghostty` stops at `COCKPIT_OVERVIEW_PAGE_BYTES` without saying so, and the page replaced the whole list with the cut array, so omitted rows lost their Goal and Issue already at the first refusal. | The server sets `stale_bindings_partial: true` on a Discover reply or refusal whose `stale_bindings` stopped at the byte limit (`stale_ghostty` returns the rows and whether one was left out). The page keeps one shown state: a Discover without a terminal list goes through `ghosttyAfterRefusal`, which replaces only the shown rows of the bindings the reply carries, adds carried rows not yet shown and keeps every other row with its stored values, `stale` or `unknown` for the reason. A successful reply goes through `ghosttyAfterDiscover`: complete, it is the whole list; partial, each shown binding it does not carry stays `stale` or `unknown` with reason `stale_bindings_partial`. Only `renderGhostty` and `retireSession` write the shown state or the list. The status line names a partial reply. |

| Test | Mutation that must make it fail |
| --- | --- |
| `stale_ghostty_marks_a_list_cut_at_the_byte_limit_as_partial` (binding) | `stale_ghostty` returns `false` when a row does not fit, or `true` for a list that fits. |
| `a_discover_refusal_cut_at_the_byte_limit_says_partial` (binding) | `show_stale_bindings` drops the partial mark or it is not serialised; the mark is serialised on a list that fits. |
| `ghostty_rows_are_replaced_only_by_rows_or_kept_with_a_reason` (browser) | Set `ghosttyShown.value` or write `ghostty-list` outside `renderGhostty` and `retireSession` (for example `null` after a refusal with rows, or an empty list after drawing); drop `expiredBinding(binding, reason)` for an uncarried shown row or the push of a new carried row in `ghosttyAfterRefusal`; return the reply alone when partial, or drop the uncarried shown rows, in `ghosttyAfterDiscover`; stop drawing the state's `stale_bindings`. |

Adjusted: `t_discover_candidates_join_no_other_reply`,
`t_binding_display_is_never_none_after_a_failed_or_expired_read` and
`closed_pane_and_failed_discover_bindings_stay_on_the_page` check the new
Discover calls; the first also checks that the merge functions read no
overview state. The approved Discover key paths include
`/stale_bindings_partial`.

Limit of the M4 tests: the browser test harness cannot run the page script.
It has no JavaScript engine and this fix adds no dependency, so the
requested rendered-row checks (success, refusal with rows, network failure;
success, `429`; a truncated `stale_bindings`) are not in the tests. The
browser test reads every write to the shown Ghostty state and the list in
the served script, the exact failed-Discover branch and the data flow of
both merges; a merge that draws the right calls with wrong row contents
outside those fragments is not caught. A one-off node run of those sequences
against a fake DOM was planned outside the worktree but not done: writing
the harness outside the worktree was not permitted in the writing session.
The wiring of the partial mark in a successful Discover
(`Discovery::associate`) has no test of its own; it shares
`stale_ghostty` with the refusal path, which is tested. The rendered
sequences are left to a JavaScript smoke run or the headed browser check.

### Checks in the worktree (round 3 fix)

`git diff --check` passed. cargo, node and the browser were not run in the
writing worktree. Formatting, clippy, build, the tests above and the
mutation runs are left to the orchestrator on the host.

Browser verification: NOT RUN.

### Step B2 round 3 fix host results (base `051f8f66` plus the fix diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd state::runtime runtime::project_control project_remove` | 275 passed, 0 failed, 7 ignored |

The rendered-DOM behaviour of the Ghostty list (success then refusal then failure, success then 429, a cut `stale_bindings`) is not exercised by an automated test; it is part of the headed Chrome acceptance check of #123.

### Step B2 review closure

The base three review rounds ended at `051f8f66` and one extra round ran at `900067aa`.
Opus approved the security and contract diff at round 2. Sol round 4 confirmed that shown
Ghostty Goal and Issue values survive refusals, failures, rate limits and a cut
`stale_bindings`. Its one remaining Medium is that the per-row reason text can be the page
reason instead of the server reason, or miss this reply's failure reason; the state
(`stale` or `unknown`) and the old Goal and Issue are kept. It does not touch an acceptance
criterion, security or data loss, so by the review closure rule it is a follow-up (#126,
`122-B2-M4r4`), with two test-strength Lows.

### Step B2 mutations observed at `9029c2fe`

Script `.rrx/i122c/mutb2.py` (and `mutb2b.py` for 16b): one mutation at a time in product
code only, the named tests run with
`cargo test --locked -p rrx --lib -- --exact --test-threads=1 <tests>`, the original bytes
restored and checked after each. The unmutated baseline of every named test passed on the
first attempt. `git status` was clean afterwards.

| # | Mutation | Tests | Result |
| --- | --- | --- | --- |
| 1 | Skip the post-`y` digest comparison | `binding::tests::t_bind_confirm_changes_send_no_write_and_keep_the_preimage`, `binding::tests::unbind_refuses_a_same_path_worktree_swap_without_history` | detected (both) |
| 2 | Leave the Project and Goal versions out of the bind digest | `binding::tests::t_bind_confirm_changes_send_no_write_and_keep_the_preimage` | detected |
| 3 | Leave the observed target out of the unbind digest | `binding::tests::t_unbind_confirm_gone_twice_sends_the_printed_clear`, `binding::tests::unbind_socket_rechecks_and_clears_a_gone_terminal`, `tmux::tests::unbind_clears_a_tmux_target_only_when_no_server_answers` | detected (all three) |
| 4 | Drop the cwd and location identities from an unknown worktree | `binding::tests::unbind_confirm_unknown_worktree_carries_the_observed_directory`, `binding::tests::unbind_refuses_a_same_path_worktree_swap_without_history` | detected (both) |
| 5 | Treat an adapter refusal as `gone` in unbind | `binding::tests::unbind_clears_a_ghostty_target_only_when_its_process_ended`, `tmux::tests::unbind_clears_a_tmux_target_only_when_no_server_answers`, `binding::tests::unbind_socket_rechecks_and_clears_a_gone_terminal` | detected (the first two) |
| 6 | Report an unreadable Ghostty executable as gone | `ghostty::process::tests::generation_present_needs_positive_evidence_of_absence`, `ghostty::adapter::tests::binding_gone_needs_the_stored_process_to_end`, `binding::tests::unbind_clears_a_ghostty_target_only_when_its_process_ended` | detected (the first) |
| 7 | Call a leftover tmux socket gone without the connect check | `tmux::tests::unbind_clears_a_tmux_target_only_when_no_server_answers` | detected |
| 8 | Observe an exited tmux pane as a live target | `tmux::tests::dead_tmux_pane_has_no_binding_observation_or_candidate` | detected |
| 9 | Extend a candidate code's expiry when it is shown again | `binding::tests::candidate_codes_name_one_target_until_the_original_expiry` | detected |
| 10 | Drop the private socket peer UID check | `local_socket::tests::binding_socket_requires_same_uid_on_both_ends` | detected |
| 11 | Accept a binding confirmation without a terminal stdin | `cli::cockpit::tests::binding_confirmation_requires_terminal_y_and_the_displayed_digest` | detected |
| 12 | Drop the control-character replacement in the confirmation text | `binding::tests::binding_prompt_escapes_directional_control_in_path` | detected |
| 13 | Remove a Project without clearing its bindings (state) | `state::runtime::terminal_bindings::tests::project_remove_soft_clears_its_live_bindings_with_a_version_bump` | detected |
| 14 | Show a failed binding list read as no binding | `binding::tests::a_failed_read_or_a_commit_shows_unknown_never_none` | detected |
| 15 | Use a stored binding value as a tmux or Ghostty operation argument | — | not run: the native command builders take only the current admission (tmux) or the current generation (Ghostty), so a stored value has no type-compatible path into them; `ghostty::adapter::tests::binding_observes_ghostty_through_a_fresh_checked_list` checks the script arguments come from the fresh generation |
| 16 | Reserve candidate-code budget for every candidate pane before its row, whether or not a code is issued | `tmux::tests::candidate_codes_never_displace_a_terminal_row_or_its_confirmed_values` | survived: the test finds the "just fits" boundary with an exhausted registry and then issues codes there; this mutation also reserves during that calibration, so the boundary moves with it. Test gap (the calibration runs the same code path); recorded as a follow-up |
| 16b | Issue a candidate code inside the row loop, before later rows are reserved (the variant the test names) | `tmux::tests::candidate_codes_never_displace_a_terminal_row_or_its_confirmed_values` | detected |

Totals: 16 mutations run (1–14, 16, 16b), 15 detected, 1 survived (16, a test gap), 0 anchor
mismatches; mutation 15 not run (no type-compatible path, see the table). Logs are under
`.rrx/i122c/mutb2-logs/`.

### P-G7 harness

The Ghostty qualification harness registers one synthetic Project with two
linked Git worktrees in its private directory. It runs the product Discover
adapter and `Discovery::associate` after each operator `cd`. The fixture
provides the projection and uses the real Git classifier with the longer test
deadlines. A passing record shows that `list.js` followed both `cd` commands
in the same terminal and that Discover inferred the registered Project and
changed the worktree identity to the second worktree. The record uses fixture
names and synthetic IDs for both observations.

The headed macOS run is pending.
[Ghostty real-machine procedure](issue-120.md#ghostty-real-machine-run)

### P-G7 harness host results (base `3653b719` plus the harness diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 cockpit:: cli::cockpit terminal_binding t_bind t_schema18 t_rrxd state::runtime runtime::project_control project_remove` | 276 passed, 0 failed, 7 ignored |

| Mutation (applied by hand, then restored) | `t_ghostty_qualify_p_g7_requires_cwd_and_reclassification` |
| --- | --- |
| Pass on the cwd transition alone | fails |
| Pass when the worktree ID did not change | fails |

The real Ghostty run of P-G7 is part of the pending operator run (B3, P-G1 to P-G7).
