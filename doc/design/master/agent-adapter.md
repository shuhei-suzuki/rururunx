# Agent Adapter Design

Proposed native-execution policy: see [result protection](agent-execution.md).
It supersedes conflicting ownership/live-worktree prerequisites only when the
new profile is implemented; historical/current implementation sections below
remain baseline descriptions, not acceptance of that proposal.

**Status:** Draft
**Scope:** MVP adapter contract

The independently reviewed [native result supplement](../native-result-receipts-design.md)
specifies acknowledged-input/Session-bound final answer acquisition and atomic
receipt-before-watch publication. Its actual managed Core collectors and receipt
transaction are integrated at `5d16952cfed3bfd74dd859a47647e2630a48ffff`
under schema7; see the [qualified component checkpoint](../../verification/agent-execution-phase2-native-consumer-checkpoint.json).
Bounded account-free controls and regression passed; receipt content does not
certify Review verdicts, authenticated providers, current installation, both-OS
four-Task operation or complete Phase2. Runtime/CLI and Review consumers remain
separate implementation work; historical baseline sections below retain their
original scope.

## 1. Goal

Allow rururunx to use heterogeneous native coding agents without hard-coding workflow logic to a provider.

Claude Code, Codex, Grok, Gemini, and open-source agents are represented through the same capability-oriented contract.

## 2. Principles

- adapter is thin
- native CLI remains authoritative
- unsupported capability is explicit
- adapter must not simulate a capability it cannot safely provide
- interactive and non-interactive launch modes are distinct
- permission interception is optional capability
- reviewer execution is separate from executor execution

## 3. Capability model

Suggested capability flags:

```text
execute
consult
review
inspect_diff
inspect_command
interactive
non_interactive
attach
resume
permission_interception
structured_output
usage_telemetry
prompt_cache_telemetry
context_checkpoint
native_goal
native_goal_status
native_goal_resume
```

## 4. Logical interface

The core implementation language is Rust. Logical API:

```text
probe() -> AgentInfo
startExecute(taskContext) -> SessionRef
startConsult(context) -> SessionRef
startReview(reviewRequest) -> ReviewRunRef
attach(sessionRef)
resume(sessionRef)
stop(sessionRef)
status(sessionRef) -> AgentSessionStatus
submitApprovalDecision(sessionRef, decision)
capabilities() -> CapabilitySet
```

Optional:

```text
subscribeEvents(sessionRef)
parsePermissionRequest(event)
parseStructuredReview(result)
usage(sessionRef) -> UsageSnapshot
cacheUsage(sessionRef) -> CacheUsageSnapshot
checkpoint(sessionRef, contextCheckpoint)
startNativeGoal?(goalContext) -> NativeGoalRef
nativeGoalStatus?(nativeGoalRef) -> NativeGoalStatus
resumeNativeGoal?(nativeGoalRef, goalContext)
```

## 5. AgentInfo

Contains:

- adapter name/version
- provider
- available executable
- model configuration support
- effort/reasoning configuration support
- capabilities
- current authentication/readiness status where detectable
- usage/token telemetry support
- provider/native prompt-cache telemetry support
- native context/checkpoint support where available
- native goal capability support where available

## 6. Session model

A session must have a stable rururunx identity independent from OS PID.

Fields:

- session ID
- project ID
- goal ID
- task ID
- agent ID
- role: executor / reviewer / consultant
- native session/process reference
- worktree
- repository/project root identity
- start timestamp
- status
- restart/reconnect metadata

## 7. Review contract

The CLI pipeline's Reviewer runs in a newly rebuilt, read-only commit snapshot, with
the diff and Task text framed as untrusted data using a unique step nonce. Its fixed
Claude argv permits only `Read,Grep,Glob`, explicitly refuses execution, write, web
and delegation tools, supplies an empty strict MCP configuration, disables slash
commands, sets `--setting-sources ""`, and disables session persistence with
`--no-session-persistence`. Qualification requires that flag and checks that the pinned CLI
accepts the empty settings-source value. The environment is assembled from the
pipeline allowlist; the prompt is delivered over stdin through shared process custody.
The Reviewer receives `GIT_CONFIG_COUNT=1`, `GIT_CONFIG_KEY_0=safe.bareRepository`,
`GIT_CONFIG_VALUE_0=explicit`, and `GIT_CONFIG_NOSYSTEM=1`. Snapshot directories shaped
like bare repositories are also refused before launch. Snapshot file contents are
explicitly marked as untrusted data in the prompt.

`result.json` is bounded to 1 MiB. Strict JSON decoding enforces depth 8, 4,096 nodes,
64 KiB strings and duplicate-key rejection before conversion to inner DTOs with
`deny_unknown_fields`. The inner schema checks enums, finding IDs, lengths and line
ranges. A successful outer envelope must identify the configured main model in its
`modelUsage` object keys and contain `structured_output`. Missing modelUsage or a
missing pinned key holds with `review_model_mismatch`; other model keys and unknown
outer fields are retained as scanned diagnostics only.

The prompt, retained result, all stderr bytes (including discarded prefixes), and
every decoded string saved in the review step are secret-scanned. Raw artifacts remain
private and become mode 0400. Detected secrets hold the step without storing an excerpt.
Bounded raw scanning decodes Unicode escapes even when JSON parsing will fail. The Store
binds decoded verdict evidence to the retained result via the stdout receipt SHA-256.
Executor prompts up to 512 KiB use the same bounded escape-decoding scan; larger
prompts reach launch preflight and are rejected before prompt storage or CLI entry.
Review prompts above 512 KiB hold before scanning or launch with
`review_prompt_too_large`. Stream scan failures hold with `secret_scan_failed` and
retain only the `scan_failed` marker.
Snapshot contents are compared with the target commit before launch and after confirmed
death. Unsupported snapshot entries such as symlinks are refused before launch.

Input should include only the context needed for the review:

- task/phase
- target revision/worktree
- review instructions
- known project rules
- required model/effort
- previous round findings when applicable

Output should preserve:

- reviewer identity
- completion state
- findings
- severity
- evidence/references
- reviewer summary
- structured failure if review could not run

The Review Engine, not the adapter, determines whether 1/2/3+ reviewer results satisfy completion policy.

## 8. Approval review contract

For permission review, the adapter should accept a normalized Approval Request and produce:

```text
APPROVE | DENY | ESCALATE
reason
confidence
risk
evidence/context
```

The reviewer process must not execute the requested operation.

## 9. Native permission integration

Each adapter may integrate differently:

- native permission callback/tool
- hooks/events
- structured stdout/event stream
- PTY prompt detection as a last resort

Provider-specific interception belongs inside the adapter; Approval Broker remains provider-neutral.

## 10. Generic CLI adapter

A generic adapter should be possible for tools that support:

- command template
- working directory
- stdin/stdout
- exit code
- optional structured response parser

Generic adapters may have fewer capabilities than first-party adapters.

The separate `execution::pipeline::CliQualifier` does not use `GenericCliAdapter`.
Runtime-only `execution.mode` defaults to `managed_native`. Default execution and
absent pipeline settings are omitted from serialization to preserve the native
policy digest. Project overlays cannot set either section. Pipeline settings
accept executable paths, exact version pins, models, Codex effort (`low`, `medium`,
`high`, `xhigh`), dedicated `CODEX_HOME`, extra PATH directories and a work root;
command templates are fixed in code.

For `cli_pipeline`, startup Q records platform, pre-epoch mode quiescence and
Codex/Claude observations. Only the qualifier and mode-aware owner startup can
produce sealed qualification records. Pipeline claim and launch APIs require a
`CliPipeline` owner and all four qualified subjects in its epoch. CLI checks cover
native Mach-O realpath/SHA-256, exact trimmed version, exact help option tokens and
successful `login status` / `--setting-sources "" auth status`. Operators configure
the native binary itself; npm Codex uses
`…/node_modules/@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex`.
Interpreter scripts cannot pin the image and refuse Q. Codex config permits only
string `model` and `model_reasoning_effort`; other keys refuse Q.

Probe commands clear the environment. Each probe starts its five-second
observation deadline immediately after spawn on a blocking worker,
capped by a 35-second overall
CLI qualification observation deadline covering image/config reads and all probes,
with 64 KiB combined output per probe requesting help (argv contains `--help`)
and four KiB for other probes. Nonblocking open and descriptor checks refuse
special files. Launch uses
`rrx-spawn-hygiene` with retained process-group custody. Probe cleanup reuses the
adapter's macOS EPERM resolver/inspector on a blocking worker retaining the
unreaped leader. Only confirmed all-dead inspection resolves EPERM;
live/unknown/inspection-error observations refuse Q. Worker handle and custody
remain retained across the observation deadline; cleanup and direct reap finish
before Q publication or another probe. Shared native signal/reap behavior is
unchanged. No Store mutex, SQLite transaction or control guard spans a probe.

Idle currency checks read current-epoch rows and the config digest.
`CliQualifier::before_launch` rechecks images, Codex config, directory separation
and PATH integrity outside Store transactions, between launch-intent commit and
spawn. Claude receives differential parser-only `--setting-sources bogus --help`
and `--setting-sources "" --help` probes: invalid values must exit non-zero or
report a parser error on stderr; stdout (help text) is never evidence of rejection,
and the empty value must succeed. Help that bypasses value validation
refuses with `setting_sources_validation_unproven`. Q sends no `-p` or Agent prompt.

The output classifiers accept complete structured output and fail closed on
missing, malformed, duplicate-key, overflowed or unrecognized-version output.
Provider and exact trimmed version select a closed wire profile; unknown pins
return `other` before decoding and custody records `wire: "unmapped"` in exit
evidence. Qualification does not imply wire compatibility.

| Provider | Exact pin | Profile |
| --- | --- | --- |
| codex | `rrx-fixture-codex-v1`, `codex-cli 0.164.0` | `codex-jsonl-v1` |
| claude | `rrx-fixture-claude-v1`, `2.1.312 (Claude Code)`, `2.1.314 (Claude Code)` | `claude-result-v1` |

Both profiles require an observed exit code and complete bounded strict JSON,
rejecting duplicate keys. Codex success requires exit 0, exactly one
`turn.started` before exactly one final `turn.completed`, no failure events,
and only `thread.started`, `turn.started`, `item.started`, `item.updated`, or
`item.completed` in between. Its fixed limit is a final `error` or `turn.failed`
with `error.code=rate_limit_exceeded` and `error.message=Rate limit reached`.
Claude success requires exit 0, `type=result`, `subtype=success`,
`is_error=false` and object `structured_output`; `api_error` and
`api_error_status` must be absent or null, and any `errors` must be an empty
string array. Its fixed limit requires `type=result`, `is_error=true`,
`api_error.status=429` and `result=Rate limit exceeded` exactly. All other
observations are `other`. Shared decoder budgets are 1 MiB/frame, depth 16,
32768 nodes, 256 KiB/string, 1 MiB total decoded strings, and 4096 entries per
object or array; Codex JSONL has a separate 16 MiB capture bound.
`codex-cli 0.164.0` has a product-classified success from an owner-authorized
pass. `2.1.314 (Claude Code)` has a recorded envelope whose projected fields do
not contradict the success rule; the `structured_output` type is unobserved
and the fixture body is synthetic, pending confirmation by the next
owner-authorized pass. `2.1.312 (Claude Code)` has documentation-based synthetic
fixtures only. Limit
fixtures are documentation-based synthetic shapes; real limit behavior is
unobserved. Future real pins require
owner-authorized pass shapes and independent review. Native file-controlled executables in
`crates/rrx/tests/support/pipeline_cli.*` implement probes and validate full step
argv, including empty arguments. Fixed step templates and the scheduler are not
installed as production execution paths.

## 11. MVP adapters

Required:

- Claude Code
- Codex
- Grok

Desired:

- Gemini
- generic CLI adapter
- local/OpenAI-compatible review adapter

## 12. Context-efficiency integration

Adapters do not decide what repository context is relevant. That belongs to the Context Efficiency Layer.

Adapters are responsible for:

- accepting a prepared Context Pack / Review Bundle reference or payload
- exposing native context limits where detectable
- reporting input/output/cached-token usage where available
- reporting provider-native cache hit/use metadata where available
- supporting native session checkpoint/summary primitives where available
- preserving stable prompt ordering when rururunx controls prompt construction and provider caching benefits from stable prefixes

If a native CLI owns its own context retrieval/caching internally, the adapter should expose what is observable without duplicating the provider implementation.

Absence of telemetry must not make the adapter unusable; it is an explicit capability limitation.

## 13. Native Goal integration

A provider may offer a native long-running goal mechanism.

Adapters may expose this as an optional capability, but the rururunx Goal entity remains authoritative.

Requirements:

- native goal use is optional
- native goal/session identifiers are persisted only as execution references
- provider-specific goal state is normalized into rururunx events
- loss of native goal state must not lose objective/completion criteria/Task DAG
- another provider can continue the Goal
- adapter fallback uses ordinary execute/consult/review interfaces with Goal/Task Context Packs

For Codex, native `/goal` may be used when technically and programmatically appropriate, but the core runtime must not require it.

## 14. Failure behavior

Adapters must return explicit failure categories such as:

- executable missing
- authentication unavailable
- unsupported capability
- launch failure
- native session lost
- parse failure
- timeout
- permission interception unavailable

Workflow Engine decides whether to retry, choose a fallback agent, or escalate.

## 15. Implemented Rust baseline (Issue #4)

Each managed registry installation has one original identity shared by its native
ports, separate from each port's origin UUID and each allocation's profile digest.
The installed Driver prefilter requires a declared native executor and one to
eight distinct declared native reviewers in that same installation. Original
composition identity, Task/executor/reviewer binding and the complete roster are
retained before activation admission. Role, alias, provider, program, declaration
digest and port origin determine each canonical roster member; the sorted members
determine the immutable Workflow contract digest. Marker selection checks the
selected allocation against that original roster without treating a per-Unit
profile as the Workflow composition identity. Public native permission and
prepared-input admission remain separate required boundaries.

Native Grok Issue 7's scoped ACP file-executor and zero-tool decision modes are specified
in [its design](../issue-7-grok-adapter.md) and [requirements](../../requirements/issue-7-requirements.md).
The explicit GrokAdapter implements a private bounded ACP actor with two scoped file
tools and zero-tool decisions. Installed Grok 1.0.46 acceptance performed owned edits,
fresh-input same-UUID continuation and a locally schema-validated DENY. Native sandbox
labels alone do not prove Task-only filesystem scope; descriptor-based ACP FS checks,
exact owner/lock/Session dispatch CAS and post-turn inventory enforce this baseline.
Prepared text is enclosed beneath a non-command first line, never sent as native control
metadata. Unknown dispatched outcomes remain Lost even after verified process death.
Only private exact native completion plus cleanup/persistence authorizes transport success;
actual OS exit code is preserved. Native aggregate usage is collected per owned prompt.
Executor writes require one unfinished owned search_replace before any syscall; a failed
host write with possible effects denies transport success even after native end_turn and
matching inventory.

Grok requests mode `0700` when creating each temporary profile directory. Before
use, it checks without following links that the entry is a directory owned by
the effective user, sets mode `0700` to account for a restrictive umask, and
checks the resulting mode. It creates `agent.md` exclusively and sets its final
mode to `0400`. Before spawning Grok and before sending `session/prompt`, the
adapter verifies the profile file's type, mode, device and inode identity, and
content digest. The temporary root selected by `TMPDIR` or the platform default
must prevent other UIDs from replacing the profile directory entry or its
ancestors, and must not pass on inherited ACL entries that grant other UIDs
access to the profile directory or the files created in it. A user-private root or a root-owned sticky
shared `/tmp` without such inherited ACL entries provides this protection. The
adapter relies on these properties of the temporary root without validating
its parent directories or ACLs.

The additive object-safe `AgentAdapter::start_structured(request, schema)` accepts
caller-owned per-turn constraints. Its default returns UnsupportedCapability;
Grok implements it; Codex now refuses Unsupported while workload ownership and
dispatch producers are unavailable. Grok delegates the registry's trait
dispatch to its existing bounded schema check and native launch path, preserving
local enum, required-property and additional-property validation. Structured event
collection alone does not establish support for arbitrary caller schemas. Review
Set policy and approval semantics remain caller responsibilities.
Shell/PTY, ApprovalReviewer, universal permission interception and restart recovery remain
unsupported. See [verification](../../verification/issue-7.md) for final review/CI status.

`adapter::AgentAdapter` supplies an object-safe async contract and extensible
`AgentRegistry`. Generic registrations load runtime argv unchanged; model/effort
settings require a native implementation and fail explicitly in the generic
baseline. PreparedInput carries exact Scope, kind, revision/version, source
versions and selected payload. ReviewBundle and ContextPack are distinct inputs.

Generic CLI advertises only `execute` and `non_interactive`. It cannot promise
read-only consultation/review/approval, interactive PTY/attach, resume, native
Goals, checkpointing or token/cache telemetry. These operations fail explicitly;
Usage uses nullable fields with an unavailable reason. Provider authentication is
unknown rather than guessed from executable presence. Native #5/#6/#7 adapters
must enforce provider-specific safety modes before advertising capabilities.

Generic launch requires persisted Project/Goal/Task ownership, exact canonical
Task worktree/branch and owning Git common directory. Base/main/master/detached
execution and Git environment overrides are rejected. Starting reserves the Task
before bounded async Git metadata preflight outside the shared Store mutex.
The adapter rechecks original lifecycle-validation Project/Goal/Task versions
before spawn and uses the same runtime-native Git environment as Git management,
while Store's task-level lock/session exclusion prevents
review/executor races. Generic processes receive only explicit environment; Generic callers
must include intentional native baseline HOME/PATH/config/auth so safety settings
remain authoritative. This Generic baseline obligation is not enforced by the generic
wrapper; automatic mixed-provider map prediction remains unsupported until the #11/
#14/#16 driver/recovery/dogfood integration supplies a reviewed provider-bound handoff.
This is not a claimed current CLI/native3 exposure. Grok separately retains its constructor native control/auth
baseline; caller-supplied controls are rejected even with identical values
and scopes eligible ordinary
caller refs without inheriting all ambient variables. The adapter never supplies bypass
flags or an empty native configuration home.

Tokio supervises private process groups without busy polling. Concurrent output
drains retain bounded 64 KiB byte tails and report truncation/I/O failures. Natural exit uses waitid NOWAIT and SIGCHLD to kill the owned group before
reaping the leader, avoiding PID reuse. Stop/drop kills the owned group; terminal
stop is idempotent. Runtime crash/SIGKILL leaves reservations conservatively
blocked, including Lost, until verified-dead recovery; intentional process-group
escapes require stronger future containment. Up to 32 terminal Sessions are
retained; release or eviction drops transient output but preserves durable state. Persisted
Session IDs remain independent from PID and native references. Restart without a
live supervisor yields SessionLost, not a fabricated reconnect. See
[issue design](../issue-4-design.md) for lifecycle and current boundaries.

NativeGoalRef contains Scope, optional SessionId and opaque provider reference.
Implementations must validate the persisted owner on status/resume and require
checkpoint input Scope to equal Session Scope. Generic prepared payload size is
observable in bytes; provider token/cache values remain unknown.

On macOS, native `/bin/ps` inspection must be available. Nonblocking drains and
frame validation share a post-spawn deadline of 250 ms in production. `rrx`
macOS unit-test builds allow 60 s for ordinary inspection and use 250 ms for
real expiry fixtures. Mandatory post-KILL direct-child reap can outlast the
observation deadline. Failed inspection preserves Lost reservations. Launch
post-spawn executor cleanup diagnostics use scoped audit events and preserve
Blocked Project native ownership metadata. Preflight/cancelled Lost may lack
native PID evidence; generic reconnection is unsupported and explicit recovery
remains necessary.

### Inspector failure diagnostics: source gates pending

[Issue60 diagnostic requirements](../../requirements/issue-60-inspection-requirements.md)
have two narrowed approvals; [component design](../issue-60-inspection-design.md) has
two independent Design2 approvals. The diagnostic-only implementation now attaches
finite value-free site/stream/EOF/status/cleanup facts at common inspector error exits,
with fixed argv and environment and bounded observation. Inspector failure
stays Unknown and keeps the original error kind.
Source2 twice approved scoped source with no C/H/M; final gates remain pending.
Local release555 FAILED (inspector deadline, stdout EOF pending) remains open;
cause and regression status unknown; not repaired.
Wrapped inspector syscall errors now render static site text plus facts, preserve kind
and have raw_os_error()=None. Inner Complete/Stream/validate and valid-live resolver
PERM retain raw values. Fact assertions target actual Context, Generic terminal/
launch-failure audit, and Grok completed-turn cleanup diagnostic/runtime failure.
Grok earlier primary errors still mask cleanup text. Generic preflight bounded-Git,
Grok pre-spawn/binding ownership/index Git and reconciliation_error host-Git remain
source-forwarding-only, unasserted routes without a stage seam. The unknown-dispatch
wrapper's cleanup-selected form has the existing native-child seam but no dedicated
fixture/fact assertion. Incidental release555 pre-spawn failure facts
are uncontrolled observation, not fixture assertion. No universal sink/counter
coverage: positive WouldBlock/status pending/interrupted counts, pending stderr and
Interrupted drain-site wiring have residual unit gaps; helper ISR test is prepared
result credit only.
Reader/driver retention and every existing Drop/reap gap remain separate/open. The
Grok receipt below stays unclassified; facts cannot grant cleanup or alter clean.

The selected Git reader Requirements4 has two independent approvals; its
[Design2](../issue-60-reader-design.md) has two independent approvals. The committed candidate implements
a Git-local actual std Child worker, caller-runtime-independent supervisor/runtime
and both reader joins, four counted jobs per call/global64. Shared native
ProcessGroup/new/reap/Drop stays unchanged. The finite ledger is27 compiled runs/
23 operators/25 intended kills, withTWO prior masked worker-join survivors retaining
zero credit; M14/M17 cover diagnostics only and R23 checks selector non-vacuity only. Source2–5
approvals address limited component deltas; Source5's three evidence-precision Lows
are dispositioned in the ledger. Public e295 bothOS CI passed DEBUG TEST and RELEASE
BUILD with full tested-tree equality, not RELEASE TEST. Earlier local macOS f072 full Debug
passed425 top-level Rust tests+2docs; distinct full Release TEST failed308/6,
later targets unrun. Older35f0 and fd406 full failures remain failed, cause AND
regression UNKNOWN. The new default suite also includes a concurrent private audit
process; no causality or exoneration is inferred. Source5 e30 CI failed in one macOS
Codex cleanup consumer, with Linux all steps passed; cause/contribution/regression
UNKNOWN. Normal main custody composition777 subsequently passed first local
macOS full default Debug and distinct Release TEST, each445 top-level Rust tests+
2docs/27ignored, plus fmt/Clippy/both BUILDs. Two independent static read-only
reviews approve only this composition without findings. CI37270293297 passed
every step on bothOS with complete tested-tree equality. Final docs-only checks
remain before limited component merge; old failures stay FAILED/UNKNOWN and
whole60/native/backend/F1/MVP remain OPEN. Production custody is None, its file
factory is test-only, and ordinary Codex remains EMPTY; no ownership/capability
is transferred between the separate custody and selected Git pools. See the current
[ledger](../../verification/issue-60-readers.md) for exact scope and history.
These process-local holders
grant no durable/full-workload proof or availability qualification.

### Grok terminal supervision receipts

The existing scoped `grok.turn_observed` event carries `cleanup_receipt` after
reconciliation. Its exact eleven keys are `owned_process_group_created`,
`cleanup_ok`, `cleanup_state`, `reap_io_kind`, `output_verified`,
`stderr_drain_state`, `stderr_read_error`, `ownership_uncertain`,
`uncertainty_by_stage`, `dispatched`, and `native_outcome`. Values are measured
facts; no receipt field feeds process ownership, PID clearing, Session state,
reservation release or transport completion.

`cleanup_state` is one of `not_attempted`,
`group_cleanup_failed_unclassified`, `reap_timeout`, `reap_error`, or `succeeded`.
`reap_io_kind` is null except on `reap_error`, where the finite crate-owned vocabulary
is `not_found`, `permission_denied`, `interrupted`, `invalid_input`, `invalid_data`,
`timed_out`, `would_block`, `unexpected_eof`, `broken_pipe`, `out_of_memory`,
`write_zero`, or `other`. No error body/debug rendering is copied. Group-cleanup
failure cause stays unclassified as policy until a separately reviewed typed consumer
exists. The shared helper erases its structured cause; bounded inspector fact text may
remain in diagnostics, but message parsing cannot recover or grant authority.

`stderr_drain_state` is `not_started`, `joined_returned`, `joined_panic`,
`joined_cancelled`, or `budget_elapsed_abort_requested`. `stderr_read_error` is
always `unavailable`: a joined drain, including a panic/cancellation join result,
does not prove successful reads. The original output verification bit becomes false
only when the existing250ms join budget elapses and abort is requested. No receipt
claims verified drain completion from that abort. `not_attempted` cleanup and
`not_started` drain on a pre-spawn stop are vacuous facts, not agent execution proof.

`uncertainty_by_stage` has exactly `native_child`, `pre_spawn`,
`in_session_binding`, and `reconciliation` booleans. Each retained flag is loaded
once after reconciliation; the all-flags total determines the original clean
operand independently of labels. A stage false means no retained uncertain entry
in that stage, not that the stage ran or was verified. Checkpoint verification
uses a separate ownership object that is never sampled into a receipt or clean
operand; a Checkpoint-labelled flag would still count if present in sampled
ownership. This sampler behavior has unit-only coverage and grants no checkpoint
runtime total or supervise-stage projection. Native dispatch/outcome are provisional
facts; matching native completion still needs every original terminal gate.

These measurements preserve the existing native250ms reap/drain budgets, group
inspection limits, error priority and unknown-dispatch rewrite. Synthetic tests cover
clean receipt/attempt windows on both OSes; forcedUnknown and stage-creation trace
proof are macOS-only. The bounded test-only projection and creation trace are excluded
from runtime authority. Historical cleanup uncertainty is not explained by receipts.

### Provider transport completion (Issue #8 integration)

`AgentAdapter::transport_succeeded(&SessionStatus)` defaults to Exited, no failure,
and actual OS exit zero. Persistent native server providers can override using their
private owned turn-completion journal after verified cleanup/terminal persistence,
without fabricating exit codes or trusting caller recovery JSON. Workflow verifies
saved SessionId/Scope/actor/role/worktree before consulting this provider method;
transport completion never replaces review/test/acceptance gate evidence.

### Bounded macOS owned-group observation (Issue #46)

STRICT [requirements](../../requirements/issue-46-requirements.md) and
[design](../issue-46-design.md) define the implemented exact owned process-group query with
bounded stderr and expected unreaped-leader evidence under explicit UNIX2003
selection semantics. Empty/error/malformed or
incomplete observations must remain Unknown. A zero exit status alone is
insufficient. Group inspection runs before leader reap. On observation failure,
cleanup attempts to kill the inspector's direct child before waiting for it if the
child is still owned and unreaped. Published XNU still traverses/allocates against
global processes. This contract does not explain prior
CI timeouts or contain detached native descendants. Non-atomic fork/exit sampling and existing partial-success
KILL with non-signalable survivors remain residual limits; Linux cleanup semantics
remain unchanged.

## 16. Native Codex component boundary (Issue #6)

The candidate Source A implementation advertises an EMPTY Codex capability set.
Probe and every new public launch/structured/resume/checkpoint/attach/approval
route return UnsupportedCapability with the fixed reason `native workload
ownership and dispatch producer unavailable`, before registry/Store access or
Git/filesystem/native/discovery work. Protocol and transport are module-private;
external callers receive no raw server, socket or RPC dispatch path. Both native
examples immediately refuse before creating any fixture. Generic factory/config
integration and earlier Workflow capture/reservation are separate open consumers.

Pure adapter/broker construction does not establish readiness. A test-only pair of
backend/producer inputs exercises the same gate; neither alone passes and ordinary
construction remains EMPTY in tests. Executed ordinary-library debug/release controls
and exact source/consumer/mutation/CI review are required for Source A acceptance.
The currently edited source is not an approved ready backend or native profile.

Existing selected-group protocol components retain exact scope, Git/CWD binding,
framing, nullable per-turn usage, private input CAS, continuation and cancellation
regressions through that private component seam. Their Exited/Stopped/restore labels
and journals are test-only component observations, never workload settlement or
hold-release certificates. Public transport_succeeded is always false; public
release refuses before transition mutation, and retention saturation refuses rather
than evicting unsettled owners. No component label/journal carries over as Stage B
settlement. Actual retained stop may only reduce its captured prior attempt via
interrupt/decline/drain and preserve uncertainty; it cannot grant or create input.
Unowned observers and stop return SessionLost, with historical reporting confined
to the unchanged in-process Store path. PID/UUID/row hints never recreate an owner.

Historical native 0.160.0 and selected-group fixture artifacts remain evidence of
those limited components. Native defaults/auth/hooks/trust and unspecified model/
effort have not been changed. Whole-workload containment/settlement, actual owning
19/58/60/14 producers, decision CWD, configuration provenance, native Task attachment,
approval broker, both-host provider and four-plus concurrency acceptance remain
mandatory/open. See [issue design](../issue-6-design.md).

### Private preparation job custody (Issue #19)

The private Codex Control can retain an actor handle, a custodian thread and a
closed resource worker outside the waiting adapter future. The selected component
uses a bounded 64-job pool, three declared slots per preparation, a 64-request
inbox and a 4096-byte encoded metadata limit. Actual join observations refund
eligible slots; opaque construction errors and unknown frames retain their
unproved reservations. Caller Drop revokes mechanical callbacks independently of
the native cancellation latch.

A normal context error with outstanding created resources retains the exact
registry entry and deferred original disposition. Complete observed joins without
unknown/outstanding work permit reconciling that deferred disposition. If the
resource already joined before the error, the existing no-work disposition can
remove/restore registry bookkeeping while actor/custodian metadata drains. Genuine
actor abandonment revokes queued effects before publishing Lost. A handler
that already sampled permission can still begin its retained worker afterward;
revocation and effect commitment are not yet linearized. A retained Lost entry
has no deferred restoration intent and needs the still-pending recovery path.
Its zero-created retention depends on accepted/in-flight counters at drop time. A genuine no-created-resource outcome may also restore/remove bookkeeping
while fixed metadata drains; neither path refunds unfinished jobs.

The resource factory is cfg(test)-only and ordinary custody selection returns
None. Public Codex availability stays EMPTY. Existing Git/preparation consumers
are not migrated to this pool. No native subprocess, cohort containment, managed
admission, persistent owner recovery, Context Pack producer or settlement
certificate is supplied. See the [selected component design](../issue-19-lifetime-component-design.md)
and [curated integration evidence](../../verification/issue-19-native-custody.md).

## 17. Native workload ownership limit

Section16 records the selected-process-group component baseline. Current native
whole-workload readiness and cleanup remain unproven: tools/helpers/hooks/frontend
routes can create other groups/sessions or delegated work. Native terminal/interrupt
ACK, empty native inventory and one selected group's death do not prove all such
resources complete. Source A removes all advertised Codex capability flags; neither fixture inputs nor
a selected-group journal establishes whole-workload eligibility or a supported-
platform release certificate.

The [strict ownership requirements](../../requirements/issue-6-requirements.md) and
[proposed correction](../issue-6-design.md#f1-correction-owned-workload-and-real-consumer-gates-proposed)
retain the implementation/backend/shared-consumer gates. Only the EMPTY/no-effect correction is being implemented for its independent
source gate; ready-backend/settlement producers and existing generic terminal-label
and Executor-only exclusion corrections remain unimplemented. No native defaults/hooks/auth are disabled, and required both-host native
roles, continuation/stop/Task attachment and four-plus concurrency remain open.

## Grok environment admission

The adapter freezes its intentional whitelisted native baseline at construction.
Caller values require current owning Project declarations: LANG, LC_ALL, LC_CTYPE,
TERM, COLORTERM and TZ may use their own ordinary values; native-whitelisted non-control
keys must exactly match the frozen value. Declared unsupported keys are harmless until
passed. RRX_ and controls cannot be passed by callers, including identical control values.
Existing syntax/Git errors retain InvalidInput; environment admission failures have a
fixed opaque InvalidConfiguration category. No environment values are audited or retained
in the name-only admission DTO.

A retained non-control baseline name declared by another Project but not by the owner
rejects launch; it is never silently stripped to select cached/default authentication.
Shared declarations permit only the same intentional runtime value. Undeclared global
native auth/settings/hooks remain intentional. All lifecycle states contribute references.
Controls keep the existing routing/identity/TLS/proxy/prefix policy plus the finite
NODE_TLS_REJECT_UNAUTHORIZED addition. Registry-valid credential-bearing/locating keys
are non-controls, including SSLKEYLOGFILE, XAI_API_KEY and unknown valid native references.
This can make combined private-provider credential configurations unsupported; use
undeclared global native auth or genuinely shared names/values. There is no privacy flag
or distinct per-Project credential-value routing.

ScopeSnapshot reads only own Project/Goal/Task/lock authority. Environment policy projects
only environment_refs through SQLite, streaming every valid name without a foreign-count
cap or foreign Project decoding/filesystem/config reads. Invalid strings do not hide
valid conflicting names; missing/non-array/non-string reference authority fails opaquely.
The bounded value-free DTO admits512baseline names/256bytes each/64KiB total and128caller
names/256bytes each, rejecting oversized configuration rather than truncating candidates.

Initial selection and final scoped Session admission use the same pure name decision.
The final Immediate transaction preserves exact P/G/T/nullable-lock and Session identity,
activity/exclusion/version guards before environment policy. Actor retains its prior
version/watch on failure and publishes the exact saved candidate on success under its
transition lock. Final own-scope/non-executor reservation checks remain before admission;
this does not introduce a new atomic non-executor fence. Production checks stop immediately
before spawn with no intervening await. SQLite and OS exec are not atomic; changes after
admission are explicitly non-retroactive. Explicit higher-version checkpoint refresh and
resume re-admission preserve native UUID/no implicit prompt replay, PID/death/Lost safety.

Explicit Project-scoped candidate inspection reports only that Project's own non-control
reference names present in the frozen baseline, including inactive Projects; it reads no
foreign inventory/activity or values. Never call it automatically from another Project's
rejection. Corrupt or mixed registry-invalid owning refs make the complete operator projection unreadable and must be repaired/cleared. An own native-control declaration blocks that Project's Grok selection even when the caller does not pass the key; another Project's identical control declaration does not revoke the intentional global native control. If
owning source cannot be reactivated to clear refs, reconstruct the adapter without the
intentional runtime variable; do not erase another Project or fall back to cached auth.

The implementation has synthetic actual-child and transaction tests; exact source review,
mutation/default full gates and native multi-Project dogfood remain separate acceptance
requirements in [verification](../../verification/issue-51.md). No schema/ACP/permission,
factory/attach or global native-control bypass is introduced. All future authoritative
state migrations must include this port in the same writer epoch/fences.
