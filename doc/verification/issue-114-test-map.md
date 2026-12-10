# Pipeline status verification map

| Changed path / boundary | Required local verification |
| --- | --- |
| state/execution/pipeline/status.rs: SQL scoping, effective Task states and safe projection | `cargo test --locked -p rrx --lib state::execution::pipeline::status::tests` |
| state/runtime/goals.rs, runtime/control.rs, cli/goal_facts.rs: authenticated read and rendering | `cargo test --locked -p rrx b9_goal_status_reports_pipeline_hold`; existing goal_cli, runtime_cli, state, daemon integration targets |
| Shared Goal response/native compatibility and Plan B composition | `bash scripts/local-ci.sh` on clean fixed HEAD, including macOS and Linux |
| D28 admission, Agent launch and retry scope | `cargo test --locked --offline -p rrx --lib -- state::execution::pipeline::tests::b9 state::execution::pipeline::tests::b8::d28` on macOS with native fixture custody |
| CLI pipeline launch admission and Fix preflight | `b9_fix_preflight_waits_for_admission`, `f_k2f_reviewer_late_scope_holds_before_intent` and native `b8_runtime_fix_flow` |
| Pipeline claim selection and claim transaction | `b9_claim_` cases and `b2_fix1_goal_base_release` on macOS |
| Daemon dispatch and accepted Executor input | `b9_tick_` cases and native `b8_runtime_fix_flow` |
| Startup epoch takeover and orphan process observation | `b9_startup_` cases and existing D20 tracker discovery tests |
| Automatic retry after certified interruption and provider limits | `b9_retry_` cases and native `f_w4_executor_missing_last_extends_probe` |
| Executor fixture stops before adoption | `cargo test --locked --offline -p rrx --lib b5_executor_flow -- --nocapture --test-threads=1` exposes the held reason and process-discovery diagnostics |
| D20 provider-wait host case | `RRX_TEST_D20_ANCESTRY=1 cargo test --locked --offline -p rrx --lib f_w4_executor_missing_last_extends_probe -- --nocapture --test-threads=1` adds birth counts relative to the launch mark when ancestry is incomplete |
| Mutation controls | Remove Project/Goal predicates separately; remove status call; replace held attention with native attention; verify intended assertions fail, then restore |

At `c9a75813`, format and diff checks passed. Compiled tests and mutations are
NOT RUN because the environment refuses Cargo temporary-directory deletion.
Independent design review stopped before child launch because `ps` is refused.
No test, review or product acceptance is inferred from these checks.
