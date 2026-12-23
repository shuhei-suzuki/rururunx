# Verification of #177

The walk test `t_a_work_walk_decides_size_tests_only_against_caps` now
checks first that each opcode is on exactly one of the seven write lists
(`NO_WRITES`, `OVER_P1`, `OVER_P2`, `OVER_P3`, `REWRITE_P1`, `REWRITE_P3`,
`WRITES_OWN`), and fails with the names of any opcode on two. Only the test
module of `crates/rrx/src/state/runtime/cockpit.rs` changes.

## Host checks

At `2d2aaaec`, from a clean worktree, on the macOS host (Apple M1 Max) with
rustc and cargo 1.100.1.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- state::runtime::cockpit::tests::t_a_work` | 5 passed, 0 failed |

## Mutations

Each mutant was applied to `cockpit.rs` at `2d2aaaec`, the two T-A-WORK
tests (`t_a_work_bytecode_reads_sizes_before_values` and
`t_a_work_walk_decides_size_tests_only_against_caps`) were run, and the
file was restored (its sha256 matched after the run). Both tests passed
before and after the run.

| Mutant | Result |
| --- | --- |
| `cast_also_over_p1`: `Cast` also on `OVER_P1` | caught by the new check (`on more than one write list: {"Cast"}`); the bytecode test also fails (`root-length-cast`) |
| `copy_also_no_writes`: `Copy` also on `NO_WRITES` | caught by the new check (`on more than one write list: {"Copy"}`) |
| `cast_also_over_p1_unchecked`: the same, with the new check off | control: caught by the synthetic rule that an in-place change keeps only the value mark, and by the bytecode test |
| `copy_also_no_writes_unchecked`: the same, with the new check off | control: survives. Nothing else catches it, since `writes` handles `Copy` in its own arm and never reads `NO_WRITES` for it |

In the first run, with the check after the synthetic rules, the
synthetic `Cast` rule failed before the check was reached; the check was
moved to the start of the test, and the run above is from after the move.
