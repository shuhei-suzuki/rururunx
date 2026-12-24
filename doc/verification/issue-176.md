# Verification of #176

The T-A-WORK walk now carries the value mark of a capped column through the
computing opcodes, checks the arguments of `AggStep` for it, and ties the
`Function`/`PureFunc` and `Variable` arms of `step` to `OVER_P3`/`OVER_P2`
(#179) (`doc/requirements/issue-176-requirements.md`,
`doc/design/issue-176-design.md`). Only the test module of
`crates/rrx/src/state/runtime/cockpit.rs` changes. A step not run is reported
as **not run**, never as passed.

- `step` carries a value mark from P1 or P2 to P3 for the opcodes of
  `COMPUTES_P3`, and from P1 to P2 for those of `COMPUTES_P2`. It carries no
  length, size, NULL or cap mark. The walk test checks that each of these
  opcodes overwrites the register it carries into (`OVER_P3`, `OVER_P2`),
  and that each opcode of `OVER_P3` and `OVER_P2` is on exactly one of
  `COMPUTES_*` and `FRESH_*` (the overwrites that carry no value of a
  register), so a new overwrite fails the test until it is put on one.
- `program_violations` reports `passes the value of {cap} to an aggregate at
  {at}` for an `AggStep` that receives a value mark in `P2 .. P2 + P5`, and,
  for every probe at every address, `cannot count the arguments of an
  aggregate at {at}` for an `AggStep` with a negative `P5`.
- The bytecode test checks with the bundled SQLite that `Concat` computes P3
  from the registers of its operands, and that the last write before
  `AggStep` of each register of `P2 .. P2 + P5` is the `Column` load of its
  argument, in order, for zero, one and two arguments.

## Limits

- A comparison result (`ZeroOrNull` and the like) carries no value mark.
- A value stored in a sorter or an ephemeral table and read back
  (`SorterData`, or a `Column` on that cursor, as for an aggregate
  `ORDER BY`, a materialized subquery or a window) carries no value mark.
  `SorterOpen` and `OpenEphemeral` are on `SORTS`, so this path is open
  only to a probe with `sorts`.
- Whether an overwrite carries a value is decided by hand when it is put on
  `COMPUTES_*` or `FRESH_*`; a wrong side is not caught.
- For example, an aggregate `ORDER BY` such as
  `group_concat(project_id, ',' ORDER BY id)` over the query of the Tasks
  page would pass the value through an ephemeral table and not be reported.
  This was checked with `EXPLAIN` on a local `sqlite3` 3.54.0, not with the
  bundled SQLite.
- `Concat` is the only computing opcode whose register roles are checked
  with the bundled SQLite; the others are checked in the synthetic walk.
- Synthetic cases outside the acceptance criteria (a separate output with
  both inputs marked, `P1 == P2`, a negative `P5` on an `AggStep` that the cap walk
  of a guarded probe does not reach) are tracked in #182.

## Host checks

On `d9f5efed38b8bc82c170d333d0c1398210bcb45f`, clean tree, macOS
`Darwin 27.2.0`, toolchain `1.100.1` (`rust-toolchain.toml`),
`CARGO_INCREMENTAL=0`, at low priority with 2 jobs, 2026-12-23 at about
13:50Z:

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- state::runtime::cockpit::tests::t_a_work` | 5 passed, 0 failed |

The full workspace run is under `scripts/local-ci.sh` below.

## Mutations

On `e1908120dac17e2389b6dd1cfcd1ddda23d724f1`, clean tree, macOS
`Darwin 27.2.0`, toolchain `1.100.1`, 2026-12-24 03:53Z-05:10Z (two runs:
parts 1-6, then parts 7-12). 31 mutations of the test module of
`crates/rrx/src/state/runtime/cockpit.rs`, in 12 parts. Each part runs the
two T-A-WORK tests (`t_a_work_walk_decides_size_tests_only_against_caps`,
`t_a_work_bytecode_reads_sizes_before_values`) before and after its
mutations; all 24 baselines passed, and the file was restored to the same
sha256 after each part. A mutation meets its expectation when a test fails
with the expected message (`fails=` exact, `fails:` contained); a control
meets it when both tests pass, or a check fails with another message, after
the check it pairs with.

**31 of 31 met.**

| Mutation | Result |
| --- | --- |
| `carry_p3_dropped` | fails: `Add of a value in 1` |
| `carry_p2_dropped` | fails: `BitNot of a value in 1` |
| `multiply_moved_to_fresh` | fails: `Multiply of a value in 1` |
| `not_moved_to_fresh` | fails: `Not of a value in 1` |
| `multiply_off_both` | fails: `Multiply is on 0 of the carry lists of its overwrite` |
| `multiply_on_both` | fails: `Multiply is on 2 of the carry lists of its overwrite` |
| `carry_from_p2_only` | fails: `Add of a value in 1` |
| `carry_from_p1_only` | fails: `Add of a value in 2` |
| `carry_other_marks` | fails: `Add without a value` |
| `clear_skipped_p3_on_p2` | fails: `Add into its input 2, values in []` |
| `clear_skipped_subtract_on_p1` | fails: `Subtract into its input 1, values in []` |
| `carry_other_skipped_on_overlap` | fails: `Add into its input 1, values in [2]` |
| `negative_p5_moved_to_cap_walk` | fails: the `cannot count the arguments of an aggregate at 1` check |
| `aggregate_unchecked` | fails: `the only argument` |
| `aggregate_range_shifted` | fails: `the only argument` |
| `aggregate_at_least_one` | fails: `no argument` |
| `aggregate_any_argument` | fails: `past the last` |
| `negative_p5_unchecked` | fails: the `cannot count the arguments of an aggregate at 3` check |
| `real_in_computes` | fails: `Real carries into a register it does not overwrite` |
| `variable_to_no_writes` | fails: `Variable of the cap parameter` |
| `function_to_no_writes` | fails: `Function` |
| `purefunc_to_no_writes` | fails: `PureFunc` |
| `offset_off_fresh` | fails: `Offset is on 0 of the carry lists of its overwrite` |
| `explain_arguments_swapped` | fails: `SELECT group_concat(goal_id, body) FROM tasks WHERE id=?1: argument 0` |
| `explain_arguments_shifted` | fails: `SELECT max(body) FROM tasks WHERE id=?1: argument 0` |
| `explain_outside_inside` | fails: `SELECT max(body) FROM tasks WHERE id=?1: register 4 holds an argument` |
| `offset_off_fresh_unchecked` (control) | survives |
| `real_in_computes_unchecked` (control) | survives |
| `variable_to_no_writes_unbound` (control) | overlap: fails a later check of the same test (`after == all(&[4, 6])`), after the `Variable of the cap parameter` check passed |
| `function_to_no_writes_unbound` (control) | survives |
| `purefunc_to_no_writes_unbound` (control) | survives |

## scripts/local-ci.sh at `a47787010af8da15f0fea1846538567c358a43af` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-24T06:48:44Z, ended 2026-12-24T08:24:16Z. Darwin arm64
  (Apple M1 Max), rustc 1.100.1, cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `dc7f633cd8f9748c5d1457de968e0802e788ac60` (contained in the
  commit).
- Load average at the start: 7.37, 6.28, 5.01.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (5039 s) | PASS: 2,123 passed, 0 failed, 45 ignored across all host targets (library 1,827; `git_owner` audit child 44, run one test at a time) |
| host-release (95 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (520 s) | PASS: 1,520 passed, 0 failed, 36 ignored (library 1,293; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The counts equal those of the #177 run: this change edits the bodies of the
existing T-A-WORK tests and adds no test.

The logs of clippy and the release build contain no compiler or Cargo warning
on macOS or Linux. Each test log has one warning line, printed by Git in a
test (`re-init: ignored --initial-branch=main`).
