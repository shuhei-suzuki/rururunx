# Issue 122 verification

## Step A

rrxd exposes Set, Clear and List for terminal bindings on control protocol 16.
Schema 18 adds the guarded table, a live-target uniqueness index and a
Project-scoped listing index. Set and Clear check their preimages in one
immediate transaction after same-UID ingress. List uses an epoch-bound cursor,
an indexed seek and bounded raw rows, fetched bytes and response bytes.

| Test | Mutation that must fail |
| --- | --- |
| `t_bind_cas_checks_confirmed_preimages` | Match a recycled version without the binding ID, omit target or Project equality, skip a Project or Goal version check, skip repository identity equality or accept a missing Goal as a wildcard. |
| `t_bind_cas_writes_require_current_human_ingress` | Route either write around ingress validation. |
| `t_bind_cas_project_list_work_ignores_other_projects` | Scan the primary key and filter out 20,000 other-Project bindings. The test measures SQLite VM steps on both the first and continuation pages. |
| `t_bind_cas_list_consumes_raw_keys_in_scope` | Skip the empty raw key, consume the lookahead, accept a stale or foreign cursor, or decode an oversized or corrupt body. |
| `t_bind_cas_list_byte_cut_resumes_at_first_unpacked_row` | Omit the response byte check or advance the cursor past an unpacked row. |
| `t_rrxd_terminal_bindings_do_not_grant_or_consume_task_capacity` | Count a live binding in R4.1 selection or claim, or require a verified terminal for Goal or Driver admission. |
| `t_schema18_all_versions_converge_and_preserve_rows` | Omit the Project index, miss a migration path, rewrite a retained row or commit a failed migration. |
| `t_schema18_refuses_schema17_open_and_preopened_writer_contract` | Accept a schema above the declared supported version or leave a contract-17 writer able to mutate schema 18. The open check uses the production compatibility check with a supported version of 17. |
| `t_schema18_only_live_targets_are_unique_across_projects` | Remove live-target uniqueness or apply uniqueness to cleared records. |
| `t_a_schema_has_no_cockpit_projection_tables` | Add a cockpit projection table to the Store catalog. |
| `t_a_proto_exact_discovery_and_replaceable_leftovers` | Retain the old protocol, drop a replaceable version, accept an older live descriptor or skip exclusive publisher ownership. |
| `service_hello_checks_selected_state_and_current_epoch_before_actions` | Accept a protocol-15 or protocol-17 Hello. |
| `t_protocol16_terminal_binding_frames` | Change the binding action tags, allow authority fields or make the target key depend on the caller's JSON field order. |

An in-memory SQLite 3.54.1 smoke check exercised the schema's foreign key and
live-only uniqueness and ran the production scan SQL. With 20,000 additional
bindings outside the selected Project, the first scan went from 57 to 55 VM
steps and the continuation from 44 to 38. Forcing a primary-key scan for the
Project scope increased the first scan from 58 to 80,056 steps.

### Host results (macOS, base `1c32f0ff` plus the uncommitted step A diff)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| `cargo build --locked -p rrx --bins` | pass |
| `cargo test --locked -p rrx --lib -- --test-threads=4 state:: runtime:: cli:: cockpit::` | 879 passed, 54 failed, 11 ignored |

Every new step A test passed. All 54 failures are in
`state::execution::pipeline`. They are the known same-UID load failures
(`death_unconfirmed`, `test context state changed`, `Git group cleanup
unconfirmed`, `pipeline startup qualification refused`) with about 715
same-UID processes:

- The base `1c32f0ff` without the diff, run with
  `cargo test --locked -p rrx --lib -- --test-threads=4 state::execution::pipeline`,
  failed 41 of 404 with the same messages, including the same three
  `pipeline startup qualification refused`.
- The two failure sets differ: 32 tests failed only with the diff, and 19 only
  on the base.
- Rerunning `pipeline::tests::b4` and `pipeline::tests::b7` with the diff and
  `--test-threads=2` passed 59 of 60, including every b4 and b7 test that had
  failed. The one failure, `b4::f_w6_unmapped_exit_evidence`, also failed on
  the base.

No failure is attributed to step A. The full `scripts/local-ci.sh` run is
still required before push. Mutation runs are pending.
