# #133 verification

Scope: the T-A-WORK bytecode walk in the test module of
`crates/rrx/src/state/runtime/cockpit.rs` (`doc/design/issue-133-design.md`).
The product code and the product SQL are not changed.

## Opcode classes

The walk knows an opcode only if it has both a write class and a flow
class (`writes` returns `None` for an opcode with no flow class). The walk
test checks that the opcodes with a write class are exactly those with a
flow class, that every opcode `writes` handles itself is known, and that
no opcode that only goes on is also a jump. Every opcode that the
`EXPLAIN` of a product probe contains is in the table: the bytecode test
reports none unknown (acceptance criterion 8). The meanings are those of
`vdbe.c` of the bundled SQLite.

| Write class | Opcodes | Why |
| --- | --- | --- |
| none | `Close`, `ColumnsUsed`, `Compare`, `CursorHint`, `DeferredSeek`, `Delete`, `ElseEq`, `EndCoroutine`, `Eq`, `Explain`, `Filter`, `FinishSeek`, `Found`, `Ge`, `Goto`, `Gt`, `Halt`, `IdxGE`, `IdxGT`, `IdxInsert`, `IdxLE`, `IdxLT`, `If`, `IfEmpty`, `IfNoHope`, `IfNot`, `IfNotOpen`, `IfSizeBetween`, `Init`, `IsNull`, `IsType`, `Jump`, `Last`, `Le`, `Lt`, `Ne`, `Next`, `NoConflict`, `Noop`, `NotExists`, `NotFound`, `NotNull`, `NullRow`, `Once`, `OpenEphemeral`, `OpenPseudo`, `OpenRead`, `Prev`, `ReleaseReg`, `ReopenIdx`, `ResultRow`, `Return`, `Rewind`, `SeekEnd`, `SeekGE`, `SeekGT`, `SeekLE`, `SeekLT`, `SeekRowid`, `SeekScan`, `Sort`, `SorterInsert`, `SorterNext`, `SorterOpen`, `SorterSort`, `TableLock`, `Transaction` | They move cursors, compare, jump, or write a b-tree or sorter, not a register. `Delete` removes a row of an ephemeral table |
| overwrite P1 | `CollSeq`, `Gosub`, `InitCoroutine`, `SoftNull`, `Yield` | Each stores a flag, a return address or NULL in P1 |
| overwrite P2 | `BitNot`, `Blob`, `Count`, `IdxRowid`, `Int64`, `Integer`, `Not`, `Real`, `Rowid`, `Sequence`, `SorterData`, `String`, `String8`, `Variable`, `ZeroOrNull` | Each stores a new value in P2 |
| overwrite P3 | `Add`, `AggValue`, `And`, `BitAnd`, `BitOr`, `Column`, `Concat`, `Divide`, `Function`, `Multiply`, `Offset`, `Or`, `PureFunc`, `Remainder`, `ShiftLeft`, `ShiftRight`, `Subtract` | Each stores a new value in P3 |
| in place or on some paths, P1 | `AddImm`, `AggFinal`, `Cast`, `DecrJumpZero`, `IfNotZero`, `IfPos`, `MustBeInt`, `RealAffinity`, `RowSetTest` | They change P1 where it is, or write it only on some paths: a loaded value may still be there |
| in place or on some paths, P3 | `AggStep`, `IfNullRow` | The same, for P3 |
| own | `Null` and `BeginSubrtn` (P2 to max(P2, P3); `Null` adds the NULL mark), `Copy` (P2 to P2 + P3, copying the marks of P1 + i), `SCopy` and `IntCopy` (P2, copying the marks of P1), `Affinity` (P1 to P1 + P2 − 1 in place), `MakeRecord` (the same, and overwrites P3), `RowSetRead` (P1 and P3 on some paths) | A range, or a copy of marks |

| Flow class | Opcodes |
| --- | --- |
| a compare jump to P2 or next | `Lt`, `Le`, `Gt`, `Ge`, `Eq`, `Ne` (they jump when `r[P3] <op> r[P1]`; a calibration in the bytecode test checks this order for each operator) |
| a test jump to P2 or next | `If`, `IfNot`, `IsNull`, `NotNull` |
| another jump to P2 or next | `DecrJumpZero`, `ElseEq`, `Filter`, `Found`, `IdxGE`, `IdxGT`, `IdxLE`, `IdxLT`, `IfEmpty`, `IfNoHope`, `IfNotOpen`, `IfNotZero`, `IfNullRow`, `IfPos`, `IfSizeBetween`, `IsType`, `Last`, `MustBeInt`, `Next`, `NoConflict`, `NotExists`, `NotFound`, `Once`, `Prev`, `Rewind`, `RowSetRead`, `RowSetTest`, `SeekGE`, `SeekGT`, `SeekLE`, `SeekLT`, `SeekRowid`, `SeekScan`, `Sort`, `SorterNext`, `SorterSort` |
| special | `Halt` (ends), `Goto`, `Init` and `Jump` (jump), `Gosub` (enters its subroutine only), `Return` (after every `Gosub` of the same P1, and next when P3 ≠ 0), `InitCoroutine`, `Yield`, `EndCoroutine` |
| next only | every other opcode with a write class |

`RowData` is not in the table: it loads a whole record into one register,
past every `Column`.

## Host checks

Code SHA `ef953922` (branch `fix/issue-133`, after the second implementation
review). The checks ran at `a35ce14e`, which changes only `doc/` after it,
from a clean worktree, on the macOS host (Apple M1 Max) with rustc and
cargo 1.100.1.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- state::runtime::cockpit::tests::t_a_work` | 5 passed, 0 failed |

## `scripts/local-ci.sh` at `9ab583f3ffe1f47e03ea56ceeb4e26d839672d70` (PASS)

The branch after the third implementation review and the confirmation of its
doc fix. The code is the same as at `ef953922`; the commits after it change
only `doc/`.

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-22T23:15:40Z, ended 2026-12-23T00:46:19Z. Darwin arm64
  (Apple M1 Max), rustc 1.100.1, cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `ffbcce7fdab3d41ea4527b57827960657013736f` (contained in the
  commit).
- Before the start: CPU used was 40.8% and 20.9% over 5 seconds, measured a
  minute apart.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4717 s) | PASS: 2,122 passed, 0 failed, 45 ignored across all host targets (library 1,826; `git_owner` audit child 44, run one test at a time) |
| host-release (96 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (551 s) | PASS: 1,519 passed, 0 failed, 36 ignored (library 1,292; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).

## Mutations

Each mutant was applied to `cockpit.rs` at `ef953922`, the two T-A-WORK
tests (`t_a_work_bytecode_reads_sizes_before_values` and
`t_a_work_walk_decides_size_tests_only_against_caps`) were run, and the
file was restored (its sha256 matched after the run). Both tests passed
before and after the run. 63 mutants: 61 caught, 1 survived as expected, 1
equivalent.

| Mutants | Result |
| --- | --- |
| The 27 of the design's table (§7), and the 28 added for the first review (classes, copies, ranges, subroutines, cursors, column names, caps declared twice, function arguments) | all caught except `unknown_accepted` |
| `unknown_accepted` (`writes` gives an empty list for an opcode on no list) | survives: equivalent. The flow-class gate refuses such an opcode first, so the default arm is not reached. The gate is checked by `flows_gate_removed_with_arm` |
| `flows_gate_removed_with_arm` (no gate, and a `writes` arm for `RowData`) | caught (synthetic `RowData`) |
| `arm_without_class_gated` (a `writes` arm for `RowData`, gate kept) | survives, as expected: the gate still refuses it |
| `no_reopen_check`, `sorter_not_a_target` | caught (a cursor opened on two b-trees, or reused for a sorter) |
| `pair_roles_ignored`, `pairs_count_once`, `alone_only` | caught (two tables tied, two pairs, a pair and a table) |
| `return_check_any_gosub` | caught (a `Gosub` of another register) |

Which of the two tests failed for each mutant is in the run summary kept
with the review records; the design's table says which check each was
expected to fail.

- `affinity_ignored` and `any_function_size` are caught by the synthetic
  test only. `goals-key-cap-cast-text` does not fail them, because `Cast`
  clears the cap mark. `goals-key-size-sign` does not fail them, because
  `sign` receives a size.
- `caps_of_all_columns` and the four `no_check_*` mutants are caught by the
  SQL controls only, as designed.

## Limits

- A value computed from a loaded value (`Concat`, arithmetic) carries no
  value mark. A load on the over-cap path is found from the `Column`
  itself, so `col || ''` is still reported as a load. What is missed is a
  function that receives a value computed from the capped column's loaded
  value (for example `instr(col || '', ?)`), and any aggregate argument:
  the arguments of `AggStep` are not checked for a value mark, computed or
  not. Follow-up: #176, which carries the value mark through the computing
  opcodes and checks the arguments of `AggStep`
  (`doc/verification/issue-176.md`).
- The test checks that the opcodes with a write class are those with a
  flow class, but not that each opcode is on exactly one write list. No
  opcode is on two today; one put on two lists could incorrectly clear a
  value mark. Follow-up: #177, which adds the check
  (`doc/verification/issue-177.md`).
- `@name` and `$name` parameters, and functions whose argument count is
  not fixed (a negative count in `p4`), are refused, failing closed.
- A probe with a cap also refuses correct SQL that reads its table as two
  rows: a self-join, an `EXISTS`, `IN (SELECT …)` or scalar subquery on the
  same table (index-only ones included), and `IdxRowid` tied to the same
  row by `SeekRowid` or `NotExists`. The walk does not follow which row
  each path reads.
- A cursor number reopened on another b-tree (as the OR optimization may
  do) is refused.
- Only `Copy`, `SCopy`, `IntCopy` and the in-place changes carry a value.
  An opcode put in the table as an overwrite that moves a value to another
  register (`Move`, if added) would drop the value mark. Since #176 the
  computing opcodes (`COMPUTES_P3`, `COMPUTES_P2`) carry it as well; an
  opcode that moves a value and is on neither list still drops it.
- The classes follow the bundled SQLite. A new opcode after an upgrade is
  reported as unknown, but a changed meaning of a known opcode is not
  detected.

## Reviews

| Round | Reviewer | Findings | Handling |
| --- | --- | --- | --- |
| 1 | Sol (implementation diff) | Medium 8, Low 4 | fixed in `7cf06a27` and `1a5059f4` |
| 1 | Opus (security and contract) | Medium 2, Low 9 | fixed, except two recorded as limits above and one as a design and record change |
| 2 | Sol (fix diff) | Medium 3, Low 1 | fixed in `ef953922` |
| 2 | Opus (fix diff) | Medium 1, Low 6 | fixed in `ef953922`, and the design and this record |
| 3 | Sol (fix diff) | Low 1 (a limit worded wrongly) | fixed in the design and this record |
| 3 | Opus (fix diff) | Low 1 (one write class per opcode is not checked) | recorded as a limit above; #177 |
| confirmation | Sol (doc fix) | Low 2 (wording of the two limits above) | reworded as suggested |

Two of the round 2 findings were raised by both reviewers: an opcode with a
write arm but no class, and a cursor number opened on two b-trees.
