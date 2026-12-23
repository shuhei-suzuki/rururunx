# Verification of #177

Every rule of the T-A-WORK walk that is chosen by opcode name now applies only
to the opcodes on its list, except the `Function`/`PureFunc` and `Variable`
arms of `step` (#179) (`doc/requirements/issue-177-requirements.md`,
`doc/design/issue-177-design.md`). Only the test module of
`crates/rrx/src/state/runtime/cockpit.rs` changes. A step not run is reported
as **not run**, never as passed.

- The walk test `t_a_work_walk_decides_size_tests_only_against_caps` checks
  first that each opcode is on exactly one of the seven write lists
  (`NO_WRITES`, `OVER_P1`, `OVER_P2`, `OVER_P3`, `REWRITE_P1`, `REWRITE_P3`,
  `WRITES_OWN`) and on exactly one of the five flow lists (`NEXT_ONLY`,
  `COMPARE_JUMPS`, `TEST_JUMPS`, `OTHER_JUMPS`, `SPECIAL_FLOW`), and fails
  with the names of any opcode on two.
- `writes` takes its named arms only for `WRITES_OWN`, the copy and null arms
  of `step` only for `WRITES_OWN`, and `successors` its named arms only for
  `SPECIAL_FLOW`. `decide` chooses its rules by name within `COMPARE_JUMPS`
  and `TEST_JUMPS`. An opcode on a list with no rule gives `None` (`writes`)
  or panics (`successors`, `decide`); the walk test calls `successors` for
  every `SPECIAL_FLOW` opcode and `decide` for every `COMPARE_JUMPS` and
  `TEST_JUMPS` opcode.

## Limits

1. The `Function`/`PureFunc` and `Variable` arms of `step` are chosen by
   name and not tied to `OVER_P3`/`OVER_P2` (#179). #176 ties them
   (`doc/verification/issue-176.md`).
2. The null tie of `step` is not told apart by a mutation: moving `Null` off
   `WRITES_OWN` also changes what `writes` gives for a range, which another
   check catches (see the last control below). The copy tie is told apart
   (`SCopy`).
3. An overlap with a new write list is seen only once that list is also added
   to `classes` in the test.
4. The direction from an arm's name to its list is not checked: an opcode
   moved off `WRITES_OWN` or `SPECIAL_FLOW` leaves a dead arm and takes the
   rule of its new list, caught only where a synthetic check covers that
   opcode.
5. A wrong classification of an opcode with no synthetic check is not caught.

## Host checks

At `1c554f2769b63d3ac3fdb847891b88bec3be1cc2`, from a clean worktree, on the
macOS host (Apple M1 Max) with rustc and cargo 1.100.1. Later commits on the
branch change only documents; `cockpit.rs` has the same SHA-256 as below.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked -p rrx --all-targets -j 2 -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -j 2 -- state::runtime::cockpit::tests::t_a_work` | 5 passed, 0 failed |

## Mutations

Each mutant was applied to `cockpit.rs` at `1c554f27` (SHA-256
`b18b4446b2ac09574c7dd1ec360eccb59c784405cbc94835699344a65909a40b`), the two
T-A-WORK tests (`t_a_work_bytecode_reads_sizes_before_values` and
`t_a_work_walk_decides_size_tests_only_against_caps`) were run with
`cargo test --locked -p rrx --lib -j 2 -- --exact`, and the file was restored.
The 24 mutants ran in two parts; in each part both tests passed before the
first and after the last mutant, and the file's SHA-256 matched after the run.

A mutant counts as caught only where the expected check fails. A control
takes away exactly one tie or check from a mutant. A control that survives
shows that the tie or check it takes away is needed; one caught elsewhere
shows only that another check overlaps it for that mutant.

| Mutant | Result |
| --- | --- |
| `cast_also_over_p1`: `Cast` also on `OVER_P1` | caught by the write-list check (`on more than one write list: {"Cast"}`); the bytecode test also fails (`root-length-cast`) |
| `copy_also_no_writes`: `Copy` also on `NO_WRITES` | caught by the write-list check (`{"Copy"}`) |
| `cast_twice_in_rewrite_p1`: `Cast` twice on `REWRITE_P1` | caught by the write-list check (`{"Cast"}`) |
| `ifnot_also_compare`: `IfNot` also on `COMPARE_JUMPS` | caught by the flow-list check (`on more than one flow list: {"IfNot"}`); `decide` also panics (`IfNot is on COMPARE_JUMPS with no rule`) |
| `copy_moved_to_over_p2`: `Copy` from `WRITES_OWN` to `OVER_P2` | caught by the synthetic `Copy` check |
| `copy_moved_to_no_writes`: `Copy` from `WRITES_OWN` to `NO_WRITES` | caught by the synthetic `Copy` check |
| `return_moved_to_next_only`: `Return` from `SPECIAL_FLOW` to `NEXT_ONLY` | caught by the synthetic `Return` check (the compare after the subroutine is reached) |
| `noop_to_writes_own`: `Noop` from `NO_WRITES` to `WRITES_OWN` | caught: `writes` is `None` for `Noop`; the bytecode test also fails (`unknown opcode Noop`) |
| `noop_to_special_flow`: `Noop` from `NEXT_ONLY` to `SPECIAL_FLOW` | caught: `successors` panics (`Noop is on SPECIAL_FLOW with no arm`) |
| `filter_to_test_jumps`: `Filter` from `OTHER_JUMPS` to `TEST_JUMPS` | caught: `decide` panics (`Filter is on TEST_JUMPS with no rule`) |
| `filter_to_compare_jumps`: `Filter` from `OTHER_JUMPS` to `COMPARE_JUMPS` | caught: `decide` panics (`Filter is on COMPARE_JUMPS with no rule`) |
| `scopy_moved_to_over_p2`: `SCopy` from `WRITES_OWN` to `OVER_P2` | caught by the synthetic `SCopy` check (no copied marks) |
| `null_moved_to_over_p2`: `Null` from `WRITES_OWN` to `OVER_P2` | caught by the synthetic `Null P3 = 0` check (no null mark); the bytecode test also fails |
| control `cast_also_over_p1_unchecked` | caught elsewhere: the synthetic `Cast` check and the bytecode test (`root-length-cast`) |
| control `copy_also_no_writes_unchecked` | survives: only the write-list check catches it |
| control `cast_twice_in_rewrite_p1_unchecked` | survives: only the write-list check catches it |
| control `ifnot_also_compare_unchecked` | caught elsewhere: `decide` panics, as the design expects |
| control `copy_moved_to_over_p2_ungated` (the `Copy` tie of `writes` and `step` taken away) | survives: the tie is what catches the move |
| control `copy_moved_to_no_writes_ungated` (the same) | survives |
| control `return_moved_to_next_only_ungated` (the `Return` tie of `successors` taken away) | survives |
| control `filter_to_test_jumps_default_rule` (`decide` gives an unnamed opcode the `NotNull` rule) | survives: the named rules are what catch it |
| control `filter_to_compare_jumps_default_rule` (`decide` gives an unnamed opcode «no jump») | survives |
| control `scopy_moved_to_over_p2_step_ungated` (only the copy tie of `step` taken away) | survives: the `step` tie is what catches the move |
| control `null_moved_to_over_p2_step_ungated` (only the null tie of `step` taken away) | caught elsewhere, by `Null P3 = 7` instead of `Null P3 = 0`, as the design expects: moving `Null` also changes what `writes` gives for a range (limit 2) |

## `scripts/local-ci.sh`

**Not run yet.**
