# rururunx

**rururunx** is a high-performance, local-first workflow runtime for coding agents. The MVP core runtime is written in **Rust**.

It does not replace Claude Code, Codex, Grok, Gemini, or open-source coding agents. It keeps them running in parallel, coordinates reviews and approvals, isolates work with Git worktrees, and escalates to a human only when needed.

The native Codex component currently advertises no executable capabilities. Its
public launch, resume, checkpoint, attach and approval routes refuse before effects
until genuine workload ownership and dispatch producers are implemented. Existing
protocol fixtures are limited component evidence; required native provider and
both-platform MVP acceptance remains open.

CLI command:

```bash
rrx
```

Long-running objectives can be launched as persistent Goals:

```bash
rrx project add ~/src/project-a
rrx project add ~/src/project-b
rrx goal "Complete the project MVP"
rrx goal status
rrx status --all
```

## Why

Coding agents can already complete substantial development work autonomously, but parallel use still leaves a human acting as the supervisor:

- watching multiple terminals
- answering permission prompts
- starting reviewers
- waiting for review rounds
- preventing concurrent edits to a reviewed worktree
- checking tests, CI, PRs, merges, and cleanup
- deciding which workflow is appropriate for a change

rururunx automates that supervision layer while keeping native agent CLIs and existing project rules intact. One runtime can supervise multiple repositories/projects at the same time.

## Core principles

1. **Do not build another coding agent.** Use native agents as executors and reviewers.
2. **Stay thin.** Avoid unnecessary planner/supervisor LLM hops on the normal execution path.
3. **Parallel by default.** Run independent tasks in isolated worktrees.
4. **Cross-agent approval.** An agent's permission request can be reviewed by a different agent before escalating to a human.
5. **Human on escalation.** Humans handle important or unresolved decisions, not routine prompts.
6. **Respect existing safety controls.** Never bypass agent permissions, repository hooks, project rules, or Git safety policies.
7. **CLI first, local first.** A desktop app, web dashboard, or cloud control plane is not required.
8. **Spend context deliberately.** Reuse stable context, retrieve only relevant repository detail, condense long sessions, and measure token use.
9. **Multi-project by default.** Run multiple repositories, Goals, and Tasks concurrently without mixing their context or rules.
10. **Goal-oriented autonomy.** Persist objectives above Tasks and keep moving through the dependency graph until explicit completion criteria are satisfied.
11. **Fast core runtime.** Use Rust to keep orchestration overhead and idle resource usage low.

## Intended workflow

```text
Consult (optional)
    ↓
Issue
    ↓
Worktree + Branch
    ↓
Requirements
    ↓
Design
    ↓
Implementation
    ↓
Impact Analysis
    ↓
Tests / Regression / Mutation Verification
    ↓
Parallel Adversarial Review
    ↓
Fix / Re-review rounds
    ↓
PR / CI
    ↓
Merge
    ↓
Cleanup
```

The runtime supports lighter workflows for small changes and stricter workflows for security-, data-, infrastructure-, or production-sensitive changes.

## Workflow classes

### QUICK

For trivial or local changes such as typos, copy changes, small CSS fixes, obvious local bugs, and small test changes.

Typical path:

```text
Worktree → Implement → Commit → Relevant Test → Review → PR
```

### STANDARD

For ordinary features, bug fixes, refactoring, and multi-file changes.

```text
Issue → Worktree → Requirements → Commit Requirements → Review Requirements
→ Design → Commit Design → Review Design → Implement
→ Impact Analysis → Commit → Tests → Review → PR
```

### STRICT

For authentication, authorization, DB schema, payment, secrets, infrastructure, deployment, public API breaking changes, and other security-boundary changes.

STRICT adds security review, broader regression coverage, required adversarial review, and staging/browser verification where applicable.

A workflow may be escalated during execution when new risk or broader impact is discovered. Automatic downgrade is not allowed.

## Cross-agent approval

```text
Executor
   ↓
Deterministic Policy
   ↓
Different Agent Reviewer
   ↓
Optional Second Reviewer
   ↓
Human
```

Examples:

```text
Claude → Codex
Codex  → Claude
Grok   → Gemini
Local agent → Claude
```

Review sets may use 1, 2, 3, or more agents with `all`, `quorum` (N-of-M), or `any` completion policies. Two-reviewer mode is a first-class configuration; Claude / Codex / Grok Triple Review is a preset, not a hard-coded requirement.

Reviewers return a decision such as:

```text
APPROVE
DENY
ESCALATE
```

with reason, confidence, and risk metadata. A reviewer does not execute the requested action itself.

## CLI direction

Planned commands include:

```bash
rrx
rrx goal "Complete the project MVP"
rrx goal --file goal.md
rrx goal status
rrx goal pause
rrx goal resume
rrx consult --agent claude
rrx run "#201" --agent codex
rrx status
rrx attach 201
rrx agents
rrx review
rrx approve
rrx stop 201
rrx resume 201
rrx logs 201
```

`rrx consult` launches a native agent for repository-aware discussion without forcing the full development workflow. A consultation can later be promoted into an Issue / Requirements / Task.

## MVP scope and priority

The first macOS release prioritizes the local development cockpit. It shows
existing Claude Code and Codex sessions by Project, Goal and Issue, surfaces
sessions waiting for a human, and lets the operator use an approved tmux pane
from the browser and Ghostty. Regular Ghostty terminals can be discovered and
focused. The cockpit runs on loopback and uses `rrxd` as the authority for
Project and Goal state. See the [cockpit milestone](doc/requirements/product-requirements.md#41a-first-release-local-development-cockpit).

The broader supervision runtime follows this path:

```text
Claude / Codex / Grok adapters
  ↓
Workflow
  ↓
Review
  ↓
Cross-agent Approval
  ↓
Goal / Scheduler / Recovery
  ↓
Full dogfood
```

Context Efficiency, multi-project isolation, verification gates, PR/merge/cleanup, CLI/TUI and audit are part of MVP Core.

Adaptive Stagehand/Jev browser automation is **MVP Optional / Stretch**. MVP browser verification is backend-neutral and must have a deterministic headed path that does not require an LLM.

The iOS/iPadOS companion PWA and Tailscale access follow the local cockpit.
The full runtime and dogfood acceptance criteria still apply.

## MVP definition

The MVP is complete when the development workflow currently performed across multiple terminal sessions can be managed from one `rrx` session, including:

- multi-project runtime with isolated project registry, Goals, context, rules, and worktrees
- global/per-project/per-agent concurrency control
- first-class persistent Goals with explicit completion criteria and Task DAGs
- `rrx goal` continuous execution across Tasks
- 4+ parallel tasks in independent Git worktrees
- Claude Code, Codex, and Grok adapters
- consultation mode
- QUICK / STANDARD / STRICT workflows
- requirements and design generation
- impact analysis
- unit / integration / E2E / regression checks
- mutation verification where required
- provider-neutral headed browser verification for UI/browser-facing changes through at least one deterministic backend
- staging verification for relevant API/auth/DB/infra changes
- configurable parallel review with 1, 2, 3, or more reviewers (including 2-reviewer mode and Claude / Codex / Grok Triple Review)
- multi-round verify → fix → commit → re-review
- cross-agent permission approval
- human escalation
- review-time worktree locking
- PR / merge / cleanup orchestration
- Git and command safety integration
- master design maintenance and periodic master-design review
- restart / resume
- audit log and human-interruption metrics
- TUI and native session attach
- context/token efficiency: repository maps, Context Packs, progressive loading, condensation, delta re-review, cache awareness, and token telemetry

See [Product Requirements](doc/requirements/product-requirements.md), [Architecture](doc/design/master/architecture.md), [Goal Runtime](doc/design/master/goal-runtime.md), [Multi-Project Runtime](doc/design/master/multi-project-runtime.md), and [Context Efficiency](doc/design/master/context-efficiency.md).

## Status

Rust executable foundation; workflow components are being implemented incrementally.
The command examples above describe the MVP target. Currently implemented:
- Issue 18 adds the Task-scoped `RepositoryContext` Rust API for lexical repository
  maps, relevance ranking, budgeted selection, file/symbol/reference expansion,
  content-hash freshness and scoped audit evidence. Mandatory rules/evidence and
  requested expansions require sufficient budget; token values are estimates.
  Inspect existing Task bindings locally with:
  `cargo run --example repository-context -- --state STATE.db --task TASK_UUID map`
  (or `select "task text"`, `expand file src/lib.rs`; `--include` admits a specific
  ignored source, `--evidence` makes its full content mandatory). Workflow and
  durable Context Pack integration remain pending. See
  [Issue 18 design](doc/design/issue-18-design.md) for limits and lexical accuracy.
- Library Git/worktree management with project ownership checks, protected branches,
  dirty-state checks, durable logical review locks and safe merged cleanup. CLI/workflow
  integration and interrupted-operation reconciliation are pending.
- `rrx project add <path>`, `project list`, `project status [UUID/name]`, and
  `project remove <UUID/name>` persist an isolated multi-repository registry.
  Missing/moved or changed sources become BLOCKED; repeat validated add for
  recovery. Removal keeps source/worktree files and history and rejects active
  work. This registry foundation does not yet run concurrent Goals/sessions.
- `rrx --help`, `rrx --version`, and `rrx config-check`. Typed runtime entities and
  transactional SQLite state/audit persistence are available in the library.
  Goal graph saves reject hard cycles, self edges, duplicate ordered pairs and
  undeclared/foreign Task references within finite node/edge bounds. The library
  hard ordering API provides no readiness or native dispatch authority.
- An extensible asynchronous Agent Adapter registry and task-scoped generic native
  process supervision. Generic adapters support noninteractive execution with
  prepared context and explicit environment. Unsupported attach/resume/review,
  interactive modes and native Goals fail explicitly; unavailable token/cache
  usage remains null. Provider adapters and execution/workflow CLI commands are
  still being implemented. See [adapter design](doc/design/issue-4-design.md).

- Grok [terminal cleanup receipts](doc/design/issue-55-design.md) record bounded facts;
  no process/PID/Lost safety change or native acceptance is claimed.

## License

TBD.

## Development

Native Grok adapter work is specified in [Issue 7 requirements](doc/requirements/issue-7-requirements.md)
and [design](doc/design/issue-7-grok-adapter.md). Its native ACP file executor and
decision-only review are implemented through an explicitly registered native provider.
Installed Grok 1.0.46 acceptance covers owned file edits, fresh-input same-UUID resume
and schema-validated zero-tool decisions. Shell/PTY, ApprovalReviewer and restart recovery
remain unsupported. Independent review and final CI evidence are tracked in
[Issue 7 verification](doc/verification/issue-7.md).

Development of rururunx should dogfood QUICK / STANDARD / STRICT classification where project rules permit. Verification should be proportional to risk: safety-critical runtime/Git/state/process changes may require STRICT treatment, while small local/documentation changes should not inherit STRICT-only gates unless policy or discovered impact requires escalation.

Install [Rust with rustup](https://www.rust-lang.org/tools/install) and Git.
The Rust workflow library now drives QUICK/STANDARD/STRICT phases through adapters
and explicit evidence ports, commits each milestone before tests/review, persists
phase/context history atomically, and raises
workflow requirements when risk or scoped policy changes. Missing test/review/PR/
merge integrations wait for evidence; review exit zero alone cannot pass a gate.
Definitive rejection permits explicit remediation; waiting evidence can be reevaluated
without relaunching its Session. Actual gate results are journaled before postgate
checks; unknown outcomes keep recovery reservations. QUICK PR-created stays nonterminal
until requested merge/cleanup gates supply evidence. Cancellation preserves native
reservations until verified termination.
The generic CLI cannot review. Workflow CLI/TUI, independent review sets (#9),
approval routing (#10), owner/restart recovery (#14), and production Context Pack publication (#19)
remain pending. Issue #18 repository-context selection is available independently. See [Workflow Engine](doc/design/master/workflow-engine.md).

Issue #19 also contains a private Codex preparation custody component, exercised
with closed file/worker fixtures. It retains job handles independently of the
waiting caller and reconciles the original registry disposition after observed
joins. Ordinary Codex availability remains empty; native process ownership and
production Context Pack publication remain pending. See
[component design](doc/design/issue-19-lifetime-component-design.md) and
[curated integration evidence](doc/verification/issue-19-native-custody.md).

Issue #41 implements passive observation of agent preparation reservations and
release only by their committing owner after a verified eligible preparation error.
Issue #14 must reconcile orphaned undispatched attempts, dropped futures/crashes,
inactive-owner preparation errors, definitive-decision publication conflicts,
marker Project/Goal-version conflicts (including Project/Goal metadata edits and
lifecycle ABA), release-token Record-version mismatches, untyped/unknown marker
errors, release CAS/executor-Lost fence failures, post-dispatch Session-binding
conflicts and unknown reversible Evaluating claims.

A marker without a Session does not prove launch began.
Retaining a failed decision publication prevents turning an intended
definitive failure/invalidation into automatic retry. Existing explicit terminal
reservation recovery stays available under its terminal-Task/dispatch fences.
External GitHub/irreversible gate outcomes are reconciled by #13.
The limited #14 retry fence refuses native marked attempts with no bound Session
through both `retry` and the Store closure transaction. Ordinary observation does
not replay them. A start error, even a fixable configuration error or a matching
terminal Session row, supplies no trusted outcome proof. These attempts block
Task/Goal progress and Project removal until genuine original-attempt recovery
exists; there is no operator retry or terminal-release escape. Pre-marker failures,
resolved bound Sessions and nonirreversible EvidencePort retries remain supported.
The genuine original-attempt recovery producer and whole #14 recovery remain open. Native provider integration also needs an atomic Session-binding
publication (#43) that preserves the unchanged Task version; the current coordinated write
increments it and can invalidate the provider's admitted snapshot.

The repository pins Rust 1.100.1 (minimum supported Rust 1.91) with rustfmt/clippy.

```bash
cargo build --locked --workspace
cargo run --locked -p rrx -- --help
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --no-fail-fast -- --test-threads=1
cargo build --locked --release --workspace
cargo install --locked --path crates/rrx
```

The test command uses the macOS host settings from local CI. `--test-threads=1`
runs tests one at a time in the harnesses Cargo starts because tests that spawn
many child processes and observe process groups within short windows interfere
with each other when run concurrently. To audit private-pool isolation in a fresh
process, the `git_owner` audit child reruns the same test binary with a cleared
environment and explicit arguments, using libtest's default parallelism. A child
failure fails the parent `host-test` step. Issue #139 tracks these failures. The
host test step takes about an hour.

Builds run from this checkout read `.cargo/config.toml`, which compiles the bundled
SQLite without allocator statistics (Issue #87). `cargo install --git`, use as a
dependency of another workspace, or an explicitly set `LIBSQLITE3_FLAGS` do not
apply it; such a build is correct but slower under parallel load.

MVP hosts: macOS and Linux. Cargo produces the local `rrx` binary; prebuilt release
packaging is not available yet. Native agents keep their own installation,
authentication, hooks and permission settings.

On macOS, process launch marks inherited descriptors >= 3 CLOEXEC and refuses
launch when that cannot be proven. On Linux, launch uses the original std/Tokio
operation without an additional hygiene pre_exec callback or descriptor hygiene.
Other targets refuse launch with `ENOSYS`.

Configuration uses TOML. Inputs are explicit during bootstrap:

```bash
rrx --config runtime.toml --project-config project.toml config-check
```

Project overlays may change per-project task limits, context budgets and agent
model/effort for agents registered in the runtime config. They cannot add agents
or change global session limits or agent executable/concurrency
settings. A project minimum workflow can only make the runtime minimum stricter.
Unknown fields, unreadable explicit files and invalid limits fail with an error.
Configuration checking does not start agents or write state. Example:

```toml
minimum_workflow = "STANDARD"
[scheduler]
global_max_sessions = 12
max_tasks_per_project = 1
[context]
enabled = true
repo_map_tokens = 2000
review_context_tokens = 12000
recent_history_tokens = 8000
[agents.codex]
max_concurrent = 6
```

Measure warm help startup after the release build. The benchmark uses Python;
P4 public-API descriptor tests also require `/usr/bin/python3 -I -S` for their
finite child probe. Python is not part of the Rust runtime:

```bash
python3 scripts/measure-startup.py target/release/rrx --runs 30
```

This reports observed wall time and platform, not scheduler idle resource usage.
See [bootstrap decision](doc/design/issue-1-design.md).

Project commands share runtime-global SQLite state: `--state <file>` overrides
`RRX_STATE_PATH`, `$XDG_STATE_HOME/rururunx/state.sqlite3`, or
`$HOME/.local/state/rururunx/state.sqlite3`. The default never changes with CWD.
For registration, the supplied path must be an exact primary Git root with a
committed local base branch. `--base`, `--name`, `--max-tasks`, `--worktree-root`,
repeatable `--rule` and `--env-ref` set project metadata. `--project-config` for
`project add` and `--rule` paths resolve relative to the source root (absolute
owned paths also work) and must stay inside it. `--clear-project-config`,
`--clear-rules`, and `--clear-env-refs` explicitly remove stored references. Environment references are names only, never `NAME=value`; native
credential forwarding is pending. Status infers registered source/task CWD or
takes a unique name/UUID. `list --all` includes removed history; list/status
support `--json`. Display-name ambiguity requires a UUID.

Interrupted worktree creation or invalidated review locks can retain reservations;
explicit audited lock reconciliation CLI is pending in restart/recovery work.
Removal remains blocked until those reservations are reconciled.

Shared macOS owned-process inspection is under STRICT follow-up
[Issue 46](doc/requirements/issue-46-requirements.md). The implementation uses exact-group,
bounded-diagnostic and unreaped-leader observation, preserving existing timeout and
uncertainty guards. Verification and independent review results are recorded in
[Issue46 evidence](doc/verification/issue-46.md). Non-atomic
sampling and partial-success KILL with non-signalable survivors remain explicit
limitations.

Grok native environment reference isolation has an MVP-blocking follow-up
[Issue51 requirements](doc/requirements/issue-51-requirements.md): synthetic foreign
Project references reached an owned fake ACP child. Global native auth/settings/hooks
remain intentional; requirements/design/source gates precede the environment fix.
The [approved design](doc/design/issue-51-design.md) specifies actual pre-spawn admission
and explicit availability limits. The source candidate adds scoped admission; independent
source/default/CI gates and real native integration remain tracked in verification.

Inspector timeout diagnostics follow the approved STRICT [Issue60 component design](doc/design/issue-60-inspection-design.md).
The diagnostic-only implementation adds finite failure facts while preserving existing
cleanup/Unknown authority. Two independent Source2/Source3 approvals cover this
diagnostic slice, merged under the recorded partial gate disposition with qualified
bothOS metadata-head CI. Local full Release TEST555 FAILED, cause and regression
status unknown.
No backend availability fix or owned-reader/workload settlement is claimed; full #60
and native acceptance remain open.

Selected Git reader lifetime has two independent Requirements4 approvals. The
[Design2](doc/design/issue-60-reader-design.md), approved by two independent reviewers, now has a committed selected Git
Child/readers implementation independent of caller runtime. Two independent
Source2–5 reviews approve their limited component deltas without C/H/M; Source5's
three evidence-precision Lows are dispositioned in the ledger. Full-source/native
acceptance remains unqualified. Earlier local macOS f072 full default Debug passed425 top-level Rust tests+2docs;
distinct full Release TEST FAILED308/6 (library PASS/FAIL; later targets unrun).
Older35f0/fd406 and historical failures remain failed/cause AND regression UNKNOWN.
The default suite now includes a concurrent private audit child; no causal role is
inferred. e295 public bothOS CI passed DEBUG TEST and RELEASE BUILD, not RELEASE
TEST. Source5 e30 CI failed in one macOS Codex cleanup consumer; Linux all steps
passed. The required final context remains unqualified, with cause/contribution/
regression UNKNOWN. Normal main custody composition777 now passed initial local
macOS full default Debug and distinct Release TEST, each445 top-level Rust tests+
2docs/27ignored, plus fmt/Clippy/both BUILDs. Two independent static reviews approve
this finite composition without findings; CI37270293297 passed every step on both
OS with complete tested-tree equality. Final docs-only checks precede any limited
component merge. Whole60/native/backend/F1/MVP remain OPEN; these new observations
resolve no historical failure cause. The [finite ledger](doc/verification/issue-60-readers.md) is27 compiled runs/
23 operators/25 intended kills/TWO masked survivors with zero credit; M14/M17 are
diagnostics-only, R23 selector-non-vacuity only. Shared native lifetime and full #60/F1 remain open.
