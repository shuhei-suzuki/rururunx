# Pipeline Goal status increment

This increment implements a bounded subset of approved #106 design section 10.
It does not change execution authority, approved safety contracts, historical
Mac Pilot acceptance criteria or full MVP #16.

Acceptance: authenticated GoalStatus reports scoped pipeline run counts, pending
cleanup count and the deliberately daemon-global provider wait, without exposing
raw bodies or granting dispatch.

The existing runtime_goal_facts transaction validates the current owner and exact
Project/Goal binding first. A private SQL projection aggregates the four allowed
run states and returns only state/version/deadline/backoff for global wait. Native
Goals omit the optional field. Raw bodies, account data, paths, cookies, PIDs and
other Projects' identities are not selected. The IPC owner/admin uses existing
ingress; another UID or unauthenticated caller gains no endpoint. Wrong
Project/Goal pairs fail before projection. Strings in text output are quoted.

Attention priority is unsupported Project limit, held run, global provider wait,
then pipeline_continuation_unavailable. Dispatch stays false because automatic
tick is absent. Legacy Task-state counts remain separately identified from run
counts. Per-Task views, cleanup details, qualification attention and complete
effective Task states remain B9 work. This is not full P2 liveness detection.

## Impact analysis

| Change | Consumer / impact |
| --- | --- |
| Optional GoalFacts.pipeline and typed DTOs | runtime/control.rs; state/runtime/goals.rs; cli/goal_facts.rs text and JSON |
| Private read-only projection | state/execution/pipeline/status.rs; same authenticated transaction; no effects |
| Existing GoalFacts matches | `rg -n 'GoalFacts' crates/rrx`: one production constructor; remaining matches use `..` |
| Master | doc/design/master/goal-runtime.md; partial observation only |

No schema, lifecycle, scheduler, native adapter, process custody or scope-binding
change. A new client reads old responses with a defaulted optional field; an old
strict decoder can reject new fields/variants, requiring a matching CLI/service.

Tests cover foreign Project/Goal rows, raw private markers, unchanged SQL rows,
real Store/ingress held attention and foreign-scope refusal. The access-control
and information-leakage security references apply. Compiled tests, regressions,
mutations and independent reviews remain required. Environment EPERM while
removing Rust temporary directories is NOT RUN, never PASS.
