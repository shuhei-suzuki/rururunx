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

### Round 1 fixes

Four confirmed findings of the first implementation review are fixed in one
change. The tests below are new; their host results and mutation runs are
still to be recorded.

| Finding | Fix | Test | Mutation that must fail |
| --- | --- | --- | --- |
| Set can store a binding that List withholds and that a Clear cannot carry | Set refuses with `TerminalBindingTooLarge` and writes nothing when the `target_key` or body exceeds `TERMINAL_BINDING_SET_BYTES` (`READ_PAGE_BYTES / 2` less 64 bytes of Clear growth) or the one-row List page does not fit. A compile-time assertion keeps a Clear carrying such a key within `REQUEST_BYTES` even at 6× escaping. | `t_bind_cas_set_bound_keeps_bindings_listable_and_clearable` | Drop or weaken the Set size check (the above-bound Set or Record update is stored), or raise the bound to the List cap (the cleared row is withheld as `TooLarge`). |
| The List scan reads overflow pages of a long `target_key` before the size check | `terminal_bindings` columns are `id, project_id, version, state, target_key, body`. The same SQL file installs every migration path and the layout reference. | `t_bind_cas_list_reads_no_overflow_page_of_a_long_target_key` | Put `target_key` (or `body`) before `version`, or select the text of an over-limit value. |
| Invalid UTF-8 in a stored body fails the whole List | `project_row` reads `project_id`, `state`, `target_key` and `body` as raw values; text that is not UTF-8 withholds that row as `Invalid`. | `t_bind_cas_list_withholds_invalid_utf8_rows_alone` | Read any of the four columns with `row.get::<String>`. |
| A stale-epoch cursor gets `Rejected` when the Project is missing | List compares the cursor epoch before the Project lookup and before any binding row. | `t_bind_cas_stale_cursor_is_checked_before_any_row` | Look the Project up, or read a binding row, before the epoch comparison. |

rrx forbids `unsafe`, so SQLite's pager counters are not reachable. The
overflow test therefore zeroes every overflow page of an over-limit
`target_key` (`TERMINAL_BINDING_BODY_BYTES + 1` and four times the cap) in a
file-backed Store and requires the first and continuation pages to answer
without error. A negative control in the same test shows that reading the
key's text then fails. The stale-cursor test denies every table read with the
SQLite authorizer, so any Project or binding read before the epoch check
fails the test.

Same-pattern checks in the step A code:

- Size bounds: both Set paths (`Absent` insert and `Record` update) pass the
  new check. Clear does not refuse for size; the 64-byte headroom covers its
  growth (`live` → `cleared`, one version digit, `updated_at`). The List caps
  (`TERMINAL_BINDING_BODY_BYTES` for body and key, `COCKPIT_KEY_BYTES` for id,
  Project and state) are unchanged.
- Column order: the scan reads `id` and `version` and only the
  `octet_length` of `target_key` and `body`; `project_row` reads the long
  columns only below their caps. No other table was added in step A.
- Stored-text reads: `project_row` (four columns); the Clear body read, which
  used `read_tx` and now refuses an unreadable or undecodable body as
  `TerminalBindingPreimageChanged` instead of failing the request; and
  `live_version`, which now treats a non-integer stored version as no match.
  The scan already maps an unreadable id to `ReadKeyUnrepresentable`, as
  §5.3 step 4 requires. Reads of `projects` and `goals` in this module use
  those tables' existing typed columns and are unchanged.
- Check order: List now matches `CockpitGoals` and `CockpitProjects`. Set and
  Clear call `owner_current` before any row. `CockpitTasks` (#119) reads the
  Goal first because its cursor carries the Goal version; it is outside step A
  and unchanged.

### Round 2 fixes

The re-review found the same class as round 1 again: a value measured or
stored one way and read another way. Round 2 closes the class with two
structural rules instead of more point fixes: one text encoding for the whole
Store, and every variable-length column after every fixed one. The tests below
are new or rewritten; their host results and mutation runs are still to be
recorded.

| Finding | Fix | Test | Mutation that must fail |
| --- | --- | --- | --- |
| A UTF-16 Store lets Set store a binding that List withholds: Set measures UTF-8 bytes, `octet_length` measures bytes in the database encoding | `Store::initialize_observed` calls `ensure_utf8` with the version and application-id check, before any reader or writer, and again under the Immediate lock and in the current-schema recheck. A database whose `PRAGMA encoding` is not `UTF-8` is refused unchanged at open, create and migrate. | `t_bind_cas_store_refuses_a_non_utf8_database` (UTF-16le and UTF-16be; the database stays empty at version 0) | Make `ensure_utf8` accept any encoding. |
| An over-long `id` or `project_id` stored before `version` makes the List walk its overflow chain | `terminal_bindings` columns are now `version, state, id, project_id, target_key, body`. `version` is checked as `typeof(version) = 'integer' AND version >= 1`, because a text value compares above 1 and would otherwise be a variable-length column in front. `project_row` loads a text value only when all four text columns are within their bounds (`BINDING_TEXT_BOUNDED`), so it never walks an over-long `project_id` to reach `target_key` or `body`. | `t_bind_cas_list_reads_no_overflow_page_of_a_long_id` (`ReadKeyUnrepresentable`), `..._long_project_id` (`Withheld(Invalid)`, the scan continues), `..._long_target_key` and `..._long_body` (`Withheld(TooLarge)`) | Move that test's column in front of `version` in `terminal_bindings.sql`. For the `project_id` test also: read `state`, `target_key` or `body` in `project_row` without the bound of `project_id`. For the `target_key` and `body` tests also: select the text of an over-limit value. |
| Low 1: only `target_key` was over-long in the overflow test | Covered by the four tests above, one per text column. | as above | as above |
| Low 2: the invalid UTF-8 test broke only `body` and `target_key`, and the bad body had an unknown field only | The test breaks `project_id`, `state`, `target_key` and `body` in four separate rows, and lists them unscoped. The bad byte in the body replaces part of the known string `worktree.git_dir`, so a lossy conversion decodes a valid binding. | `t_bind_cas_list_withholds_invalid_utf8_rows_alone` | Read any of the four columns with `row.get::<String>`, or convert stored text with `String::from_utf8_lossy`. |
| Low 3: the frozen design shows the old column order | Frozen `doc/design/issue-117-cockpit-design.md` §7.1 lists `id, project_id, …` as decided then. The current column order is in `doc/design/master/architecture.md`, in the `terminal_bindings` paragraph of the SQLite section. | — | — |

The overflow tests use one fixture, `with_long_column`. It stores three
bindings of one Project in a file-backed Store, writes an over-limit value
(`TERMINAL_BINDING_BODY_BYTES + 1` and four times the cap) into one column of
the middle row, and then zeroes every overflow page of that row's table
record. The pages are found by following the record's own overflow chain from
its table b-tree cell, so the index entries of `id` and `project_id` keep
their overflow pages: index seeks must read their whole key and are not what
is under test. A negative control reads `length(body)` of the record and must
fail. Each test lists the Store page by page with a maximum of 1 and of 32, so
the long row is both the lookahead and the candidate.

Same-pattern checks:

- `octet_length` bounds elsewhere in Store readers: the cockpit readers in
  `crates/rrx/src/state/runtime/cockpit.rs` bound `projects`, `goals`,
  `tasks` and `pipeline_runs` text with `octet_length` against Rust-side byte
  limits. They rely on the same UTF-8 assumption and are covered by the same
  entry check; none of them changed.
- Positional inserts into `terminal_bindings` now name their columns: two in
  `crates/rrx/src/state/execution/pipeline/tests.rs` and two in the
  `terminal_bindings.rs` tests. Every migration path and the layout reference
  still install the one `terminal_bindings.sql`.
- Read-only connections opened outside `Store` (`execution/phase.rs`,
  `native_phase/terminal.rs`, `managed_binding/snapshot.rs`) open a database
  the Store has already opened and checked, and do not read
  `terminal_bindings`.

## Step A mutations observed at `6210740c`

Each mutation was inserted alone into the product code or `terminal_bindings.sql`, the named tests were run with `cargo test --locked -p rrx --lib -- --exact --test-threads=2 <tests>`, and the original bytes were restored and compared. The unmutated baseline of every listed test passed.

| Mutation | Tests run | Result |
| --- | --- | --- |
| Record matches the version without the id | `t_bind_cas_checks_confirmed_preimages` | detected |
| Record skips the `target_key` comparison | `t_bind_cas_checks_confirmed_preimages` | detected |
| Project list scans without `terminal_bindings_by_project` (`NOT INDEXED`) | `t_bind_cas_project_list_work_ignores_other_projects` | detected |
| Clear skips the Project version check | `t_bind_cas_checks_confirmed_preimages` | detected |
| Clear skips the Goal version check | `t_bind_cas_checks_confirmed_preimages` | detected |
| Clear treats `goal: None` as a wildcard | `t_bind_cas_checks_confirmed_preimages` | detected |
| Binding writes bypass `HumanIngress::check` | `t_bind_cas_writes_require_current_human_ingress` | detected |
| Set skips the repository identity check | `t_bind_cas_checks_confirmed_preimages` | detected |
| Schema omits `terminal_bindings_by_project` | `t_schema18_all_versions_converge_and_preserve_rows` | detected |
| Set skips the listable bound | `t_bind_cas_set_bound_keeps_bindings_listable_and_clearable` | detected |
| Set skips both size checks | `t_bind_cas_set_bound_keeps_bindings_listable_and_clearable` | detected |
| `target_key` before `version` | `t_bind_cas_list_reads_no_overflow_page_of_a_long_target_key` | detected |
| `id` before `version` | `t_bind_cas_list_reads_no_overflow_page_of_a_long_id` | detected |
| `project_id` before `version` | `t_bind_cas_list_reads_no_overflow_page_of_a_long_project_id` | detected |
| `body` before `version` | `t_bind_cas_list_reads_no_overflow_page_of_a_long_body` | detected |
| `ensure_utf8` accepts any encoding | `t_bind_cas_store_refuses_a_non_utf8_database` | detected |
| Stored text read with `String::from_utf8_lossy` | `t_bind_cas_list_withholds_invalid_utf8_rows_alone` | detected |
| List checks the cursor epoch after the Project lookup | `t_bind_cas_stale_cursor_is_checked_before_any_row` | detected |
| `version` CHECK without `typeof(version) = 'integer'` | the four `t_bind_cas_list_reads_no_overflow_page_of_a_long_*` tests and `t_schema18_all_versions_converge_and_preserve_rows` | **survived** |

Result: 18 of 19 detected, 0 anchor mismatches. The survivor is a test gap, not an equivalent mutation: every listed test stores an integer `version`, so no test tries to store a text `version`. A test that tries to store a non-numeric text `version` and expects the CHECK to refuse it would detect this mutation; it is recorded as a follow-up Low.
