# Stage 1 daemon environment

Run the rrx CLI itself, including daemon start, status and recovery, from a
credential-free environment. No same-user process, even a short-lived CLI, may
carry credentials in arguments or environments. The owner's residual acceptance
and isolation conditions in design §12 still apply. Self-targeted process-info
rules do not block all reads of other processes; parent libproc task info and
sysctl argument/environment reads remain exposed.

`rrx daemon start` uses `env_clear()` and `cli::daemon::environment(mode)`.
In `cli_pipeline` it inherits only HOME, USER, LOGNAME, PATH, TMPDIR, LANG,
LC_ALL, LC_CTYPE, LC_MESSAGES, TERM, XDG_CONFIG_HOME, XDG_DATA_HOME,
XDG_STATE_HOME and XDG_CACHE_HOME. Proxy and Node settings are excluded.
`managed_native` keeps the current fixed list. Arbitrary prefixes and credential
names are excluded in both modes. Configure credentials with each provider CLI's
login/file-based authentication (for example the configured Codex auth.json),
outside rrxd's arguments/environment; do not add API-key names to the allowlist.

Managed native no longer inherits GROK_*, CODEX_* except CODEX_HOME, BUN_*,
OPENSSL_*, TZ, COLORTERM, LC_* except LC_ALL/LC_CTYPE/LC_MESSAGES, or
XDG_RUNTIME_DIR, and API-key variables such as OPENAI_API_KEY no longer reach
rrxd. Move needed tool settings to explicit configuration. The owner accepted this
compatibility impact on 2026-10-20. Before resuming managed native, authenticate
each provider CLI with its own login (for example `codex login`, `claude` login),
not with API-key environment variables.

For direct `rrx serve`, supply an allowlisted credential-free environment before
exec. Both modes refuse token-like names before opening state. AWS_ is matched
after ASCII uppercasing the name. Refusal reports names without values, and does
not prove that allowed values are secret-free. Proxy URLs and other allowed
managed-native settings must contain no embedded credentials.

The Store view's `pending_cleanup` lists each pending run/seq/attempt with its
last failure class and rrx-derived path. Today operators can see cleanup failures
in the daemon log; Goal/run status does not yet render these obligations (B9).
`checkout_remove` includes filesystem
or registration mismatch failures; `tmpdir_remove` identifies TMPDIR removal.
`cleanup_sweep` identifies an inventory/read failure and reports the derived
checkout path; it uses the same per-obligation backoff. If recording is unavailable,
the daemon logs only the fixed failure class and continues with other runs.
Control-boundary contention is deferred to the next sweep without recording a
failure, changing an obligation's backoff or logging a cleanup failure.
Cleanup never holds, abandons or reopens a run, and never changes cursor versions.
The daemon retries each obligation after an exponential delay (2 to 256 seconds).
Restore permissions on the reported private path and let the sweep retry; no
recovery command is required. Inspect mismatched Git administrative registrations
before repairing them; only the exact checkout's registration may be removed.
Never run Project-wide worktree prune to resolve one obligation. Do not manually
delete resources without confirmed process death. Immutable flags, ACLs and deep
trees can also prevent deletion; inspect and repair only the reported private
directory, never follow replacement links or apply recursive metadata changes to
files that may be hardlinked outside it. Cleanup failure affects disk usage, not
the recorded test result. Pending terminal cleanup survives owner restart; active
running/held runs require the normal full epoch takeover first.

## One-Project macOS Pilot

Use an isolated macOS account and an approved private GitHub test repository.
The example below assumes a clean clone on `main` with matching GitHub fetch
and push origins. Its Actions workflow runs for draft PRs on
`pull_request: opened`. The account needs Issue and draft PR write access,
branch creation access, and Actions read access on that repository.

Build the reviewed revision with `cargo build --locked --release -p rrx --bin rrx`.
Set these values in Bash or Zsh and use the same binary for the daemon and CLI.

```sh
rrx_bin=/absolute/path/to/target/release/rrx
pilot_root=/private/tmp/rrx-pilot-operator
pilot_clone=/absolute/path/to/pilot-clone
pilot_repo=OWNER/REPO
pilot_state="$pilot_root/state.db"
pilot_config="$pilot_root/rrx.toml"
```

Create a new mode-0700 `pilot_root` and its mode-0700 `work` subdirectory,
outside the Project. The work path accepts ASCII letters, digits,
underscores, hyphens and slashes, with a maximum of 48 bytes. Follow the
[real CLI procedure](verification/issue-106-b7.md#owner-による-real-cli-pass-と上限の計測)
for the dedicated Codex login directory and exact CLI version evidence.
Configure `gh` with host-local authentication. Put the configuration below
in `rrx.toml`. The example versions are previously observed profiles. Use
the actual qualified binaries and banners from the owner pass.

```toml
[execution]
mode = "cli_pipeline"

[pipeline]
work_root = "/private/tmp/rrx-pilot-operator/work"
github_cli = "/absolute/path/to/gh"

[pipeline.clis.codex]
executable = "/absolute/path/to/codex"
version = "codex-cli 0.164.0"
model = "gpt-6.1-sol"
effort = "medium"
codex_home = "/absolute/path/to/dedicated-codex-home"

[pipeline.clis.claude]
executable = "/absolute/path/to/claude"
version = "2.1.314 (Claude Code)"
model = "claude-opus-5-5"
```

Run each command after the preceding one succeeds. `config-check` validates
configuration. Startup separately checks executables and authentication.

```sh
"$rrx_bin" --config "$pilot_config" config-check
"$rrx_bin" --state "$pilot_state" --config "$pilot_config" daemon start --json
"$rrx_bin" --state "$pilot_state" project add "$pilot_clone" --name pilot --base main --max-tasks 1
```

This example Task implements addition in `src/calc.py`. The base already
contains a failing test for `add(2, 3) == 5`. Save this operator-authored
TestsProfile as `tests.json` in `pilot_root`.

```json
{
  "commands": [{
    "id": "unit", "category": "tests", "program": "/usr/bin/python3",
    "args": ["-m", "unittest", "discover", "-s", "tests"], "cwd": ".",
    "timeout_seconds": 60, "drain_seconds": 5, "stdout_bytes": 65536, "stderr_bytes": 65536
  }],
  "applicability": {
    "tests": "Required",
    "typecheck": {"NotApplicable": {"reason": "Sample has no type checker"}},
    "lint": {"NotApplicable": {"reason": "Sample has no linter"}},
    "build": {"NotApplicable": {"reason": "Sample is interpreted"}}
  }
}
```

```sh
"$rrx_bin" --state "$pilot_state" project admit-tests pilot --profile "$pilot_root/tests.json"
"$rrx_bin" --state "$pilot_state" project status pilot --json
```

### Issue and Goal

Use an existing approved Issue or create one. Set `pilot_project_version`
from `project.version` in the status JSON. For creation, save `issue.toml` in
`pilot_root` using the fields below. Record the returned `number` and
`source_ref`.

```toml
title = "Implement sample addition"
background = "The sample calculator has an unimplemented add function."
purpose = "Exercise one isolated Goal from source change through CI."
acceptance_criteria = ["add(2, 3) returns 5", "The admitted unittest passes"]
non_scope = ["Verification changes", "Merge or deployment"]
```

```sh
pilot_request_id=$(uuidgen)
"$rrx_bin" --state "$pilot_state" pipeline issue-create --project pilot \
  --expected-project-version "$pilot_project_version" --repo "$pilot_repo" \
  --workflow standard --file "$pilot_root/issue.toml" --request-id "$pilot_request_id"
```

On an unknown result, inspect GitHub and reconcile with the same
specification and request ID plus `--reconcile-number` for the observed
Issue. In `goal.toml`, replace the example version and URL with the
observed Project version and the Issue's canonical URL.

```toml
project = "pilot"
expected_project = 1

[plan]
dependencies = []

[plan.definition]
title = "Verify sample addition"
objective = "Implement add in src/calc.py and pass the admitted tests."
constraints = ["Limit changes to src/calc.py"]
non_goals = ["Modify tests", "Merge or deploy"]
source_refs = ["https://github.com/OWNER/REPO/issues/1"]

[[plan.definition.criteria]]
id = "verified"
description = "The required Task and Goal checks pass."
evaluator = { kind = "required_tasks_verified" }

[plan.execution]
max_fix_rounds = 2
max_limit_waits = 3
blocking_severity = "medium"
task_scopes = { add = ["src/calc.py"] }

[[plan.tasks]]
key = "add"
title = "Implement add(a, b) in src/calc.py"
acceptance_criteria = ["add(2, 3) returns 5", "The existing unittest passes"]
executor = "codex"
reviewers = ["claude"]
workflow = "STANDARD"
risk = "R2"
```

```sh
"$rrx_bin" --state "$pilot_state" goal --plan "$pilot_root/goal.toml" --json
```

Set `pilot_goal` from `facts.goal` in the acceptance response. The daemon
takes eligible steps automatically. For holds, use the typed attention
reason and recovery cursor. Stop through `daemon stop` and confirm that
the service stopped before restarting with the same state and config.

```sh
"$rrx_bin" --state "$pilot_state" goal status "$pilot_goal" --project pilot --json
"$rrx_bin" --state "$pilot_state" goal tasks "$pilot_goal" --project pilot --json
"$rrx_bin" --state "$pilot_state" attention --project pilot --json
```

### PR and CI

After completion, use the Goal status `facts.version` and
`facts.pipeline.completion.head` as `pilot_goal_version` and `pilot_head`.
Set `pilot_issue` to the GitHub Issue number.

```sh
pilot_source=("$pilot_goal" --project pilot --repo "$pilot_repo" --issue "$pilot_issue"
  --expected-goal-version "$pilot_goal_version" --expected-head "$pilot_head")
"$rrx_bin" --state "$pilot_state" pipeline pr-plan "${pilot_source[@]}" --json
```

Review the preview. Take `source.expected_project` and `plan_sha256` from
the same response as `pilot_project_version` and `pilot_plan_sha256`.
After approval, pass the unchanged arguments to each operation. Use the
same `pr-push` or `pr-create` arguments to reconcile a lost response.

```sh
pilot_approval=("${pilot_source[@]}" --expected-project-version "$pilot_project_version"
  --plan-sha256 "$pilot_plan_sha256")
"$rrx_bin" --state "$pilot_state" pipeline pr-authorize "${pilot_approval[@]}"
"$rrx_bin" --state "$pilot_state" pipeline pr-push "${pilot_approval[@]}"
"$rrx_bin" --state "$pilot_state" pipeline pr-create "${pilot_approval[@]}"
"$rrx_bin" --state "$pilot_state" pipeline pr-check "${pilot_approval[@]}" \
  --workflow ci.yml --wait-seconds 900
```

Use the actual workflow basename. Record Issue and PR URLs, Goal, reviewed
SHA, local test and review decisions, workflow run and attempt, result,
duration and human interventions. The Pilot ends at the draft PR and CI
observation.

Stage 1 admits one potentially live process step per daemon across all
Projects, with the slot still occupied while death is unconfirmed. Two
registrations can demonstrate routing. The Pilot's parallel run and the
four-Project MVP acceptance need a separately qualified execution design.
