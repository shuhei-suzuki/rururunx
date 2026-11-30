# Cockpit association verification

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

Host verification covers the association tests, the projection and tmux
regressions, the named mutations, and the headed browser flow with qualified
terminal adapters.

### Host results (macOS, base `1c32f0ff` plus the uncommitted step B1 diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 175 passed, 0 failed, 7 ignored (7 `cockpit::assoc` tests) |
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
| `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` | 183 passed, 0 failed, 7 ignored |
| `scripts/test-outside.sh cockpit-serve rrxd-endpoint` | 10 and 8 passed |

The mutation runs and the full `scripts/local-ci.sh` run are pending.
