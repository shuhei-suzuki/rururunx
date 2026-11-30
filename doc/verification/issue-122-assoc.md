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
