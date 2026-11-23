# Pipeline status verification map

| Changed path / boundary | Required local verification |
| --- | --- |
| state/execution/pipeline/status.rs: SQL scoping and safe projection | `cargo test --locked -p rrx status_scopes_rows_and_omits_raw_bodies` |
| state/runtime/goals.rs, runtime/control.rs, cli/goal_facts.rs: authenticated read and rendering | `cargo test --locked -p rrx b9_goal_status_reports_pipeline_hold`; existing goal_cli, runtime_cli, state, daemon integration targets |
| Shared Goal response/native compatibility and Plan B composition | `bash scripts/local-ci.sh` on clean fixed HEAD, including macOS and Linux |
| Mutation controls | Remove Project/Goal predicates separately; remove status call; replace held attention with native attention; verify intended assertions fail, then restore |

At `c9a75813`, format and diff checks passed. Compiled tests and mutations are
NOT RUN because the environment refuses Cargo temporary-directory deletion.
Independent design review stopped before child launch because `ps` is refused.
No test, review or product acceptance is inferred from these checks.
