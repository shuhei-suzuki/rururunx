# Pipeline Goal status increment

This increment implements a bounded subset of approved #106 design section 10.
It does not change execution authority, approved safety contracts, historical
Mac Pilot acceptance criteria or full MVP #16.

Authenticated GoalStatus reports scoped pipeline run counts, pending cleanup,
daemon-global provider wait and effective Task state counts. GoalTasks shows
the same effective state for each Task in the page. Both are read-only
observations.

The existing runtime_goal_facts transaction validates the current owner and exact
Project/Goal binding first. A private SQL projection aggregates the four allowed
run states and returns only state/version/deadline/backoff for global wait. Native
Goals omit the optional field. Raw bodies, account data, paths, cookies, PIDs and
other Projects' identities are not selected. The IPC owner/admin uses existing
ingress; another UID or unauthenticated caller gains no endpoint. Wrong
Project/Goal pairs fail before projection. Strings in text output are quoted.

GoalStatus and the attention queue use the same Goal-level reason when rendering
an existing Goal item. After an unsupported Project limit and held runs, a
provider wait takes priority only for a Running Goal whose own running run has a
latest step that is a planned Agent step. Other accepted pipeline Goals report
`pipeline_continuation_unavailable`. The global wait metadata remains visible
independently of that reason. Dispatch stays false until automatic tick is wired.

Both Task readouts project the latest step of each run under the validated
Goal, Project and Task binding. Tasks without a run use their stored state.
Held and terminal run states take priority. A planned Agent step can report
quota wait. A planned process step can report capacity wait; this uses the
same process-slot predicate as launch admission. The only additional global
observation is whether that slot is occupied. The CLI prints effective Task
state counts alongside run counts. Recorded Task detail retains the stored
state for comparison with the effective state.

Schema 13 adds a partial index with the process-slot predicate. The index
contains only potentially live process steps. The Task read consults it
only for a planned process step that can be waiting for capacity. Exact
schema-12 validation precedes the atomic schema upgrade, including the
writer contract guards. Existing run, step and wait rows are retained.

## Coverage of #106 section 10

| Surface | Present and remaining behavior |
| --- | --- |
| Goal `pipeline` response | The optional `PipelineGoalStatus` carries scoped run/cleanup counts and sanitized wait metadata. The mode field, Goal ref and journal head, Goal check run view, completion evidence (head, digest, epoch), and `native_exhaustion` are pending. |
| Daemon wait | Reports state, deadline, backoff and version. The version distinguishes observations across wait transitions. Probe references are omitted so a wait cannot disclose a different Project's run and step identifiers. |
| Goal attention | Held and provider waits use the shared reason above. Goal-level `PipelineUnqualified`, `ExecutionModeMismatch`, `PipelineActive`, and automatic dispatch are pending. The queue still uses its existing criteria for deciding which Goals and Tasks appear. |
| Goal Resume | The queue's Resume operation and the lifecycle IPC response both use `Unavailable(ExecutionModeMismatch)` for an accepted pipeline Goal. Pipeline Resume itself is pending. |
| Task readouts | GoalStatus state counts and GoalTasks effective states are projected. `TaskFacts.pipeline` and per-obligation cleanup details are pending. |
| Events | Scoped pipeline events in `rrx events` are pending. |

## Impact analysis

| Change | Consumer / impact |
| --- | --- |
| Optional GoalFacts.pipeline and typed DTOs | runtime/control.rs; state/runtime/goals.rs; cli/goal_facts.rs text and JSON |
| Private read-only projection | state/execution/pipeline/status.rs; same authenticated transaction; no effects |
| Shared Goal attention | state/runtime/goals.rs and state/runtime/read.rs; both apply the same reason to an accepted Goal; native reason and queue inclusion retain their existing rules |
| Effective Task states | state/runtime/goals.rs and the CLI share existing `TaskState` values with the scoped SQL projection in state/execution/pipeline/status.rs. The launch admission predicate is reused without changing the transaction or slot rules. |
| Resume refusal | runtime/control.rs and the two Store readers share the typed reason. The lifecycle command rejects the pipeline Goal before writing an acknowledgement or changing state. |
| Scope and status schema | The v12 layout includes a scoped run index and a byte-length constraint for Task binding keys. The v13 upgrade adds the process-slot index and validates the current layout. |
| Existing GoalFacts matches | `rg -n 'GoalFacts' crates/rrx`: one production constructor; remaining matches use `..` |
| Master | doc/design/master/goal-runtime.md; partial observation only |

The live control protocol moves from 4 to 5 when `states` gains effective
pipeline semantics. The exact protocol handshake rejects a live service with
the previous interpretation before sending a read request. The existing
same-state descriptor replacement rules cover stopped services with protocols
1 through 5. Upgrade the CLI and restart the daemon with the matching version.

Tests cover foreign Project/Goal rows, raw private markers, unchanged SQL rows,
the local planned Agent step required for a provider wait, reason priority,
native omission, and shared Goal attention through the scoped Store entry points.
Task verification exercises the latest attempt, both wait reasons, all stage
mappings and terminal run precedence. The two authenticated Task readouts
are checked against the same persisted hold and unchanged Task row.
The access-control and information-leakage security references apply.
Record compiled tests, mutations and independent reviews in the verification log.
