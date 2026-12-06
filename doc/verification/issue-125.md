# #125 verification

Scope: the T-A-PURE Goals `ReadKeyUnrepresentable` refusal, and the T-A-WORK
bytecode check's size tests and Project existence check. The rest of the #119
results stay bound to their own SHA in [issue-119.md](issue-119.md).

## Host checks

Code SHA `d60b5e7d` (branch `fix/issue-125`), macOS host, `CARGO_TARGET_DIR`
outside the repository.

| Command | Result |
|---|---|
| `cargo fmt --all` | no change |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- cockpit t_a_` | 234 passed, 0 failed, 7 ignored |

The full `scripts/local-ci.sh` run is still required before push and is
recorded here when it runs.

## Negative controls in T-A-WORK

Each is one replacement in a production SQL text; the check must report the
named violation (asserted in the test).

| Control | Replacement | Expected violation |
|---|---|---|
| `goals-key-cap-widened` | Goals page key guard `<=:key_cap` → `<=:key_cap+1` | `reads id past the cap of id` |
| `project-exists-version` | Project existence `id=?1` → `id=?1 AND version>=1` | `opens the table` |

## Mutations

Run by `.rrx/host/mut-125.py` (untracked helper). A mutant counts as caught
only if it compiles, its test runs, and the test fails at an assertion in the
test's own file.

| Mutation | Test | Result |
|---|---|---|
| Goals reader skips rows with an unrepresentable key | `t_a_pure_and_noreconcile_success_and_refusal_preserve_state` | caught (`runtime/control/cockpit.rs` assertion) |
| Goals reader writes on its typed refusal | same | caught (`runtime/control/cockpit.rs` assertion) |
| A size test decides its over-cap branch against any operand | `t_a_work_bytecode_reads_sizes_before_values` | caught (`state/runtime/cockpit.rs` assertion, `goals-key-cap-widened`) |
| The index-only check is dropped | same | caught (`state/runtime/cockpit.rs` assertion, `project-exists-version`) |

## Limit

The bytecode check confirms that a size test compares with a bound parameter
as bound. The value bound to each cap parameter is checked by the reader tests
(the byte caps they assert), not by the bytecode walk.
