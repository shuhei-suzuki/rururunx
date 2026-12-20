# #125 verification

Scope: the T-A-PURE Goals `ReadKeyUnrepresentable` refusal, and the T-A-WORK
bytecode check's size tests and Project existence check. The rest of the #119
results stay bound to their own SHA in [issue-119.md](issue-119.md).

## Host checks

Code SHA `272d1e7f` (branch `fix/issue-125`), macOS host, `CARGO_TARGET_DIR`
outside the repository.

| Command | Result |
|---|---|
| `cargo fmt --all` | no change |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- cockpit t_a_` | 234 passed, 0 failed, 7 ignored |

## `scripts/local-ci.sh` at `b59bf7fb0fc6f6b00be0298ae5dd997c05139f31` (PASS)

The branch with the current `main` merged in.

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-20T08:42:29Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1,
  cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `13201804c7b6a433dd18f0487375abeeca3bb259` (contained in the
  commit).
- Before the start: no rustup override, and none of the compiler, wrapper or
  target directory variables in the environment. CPU used was 27.4% over 5
  seconds just before the start.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4727 s) | PASS: 2,117 passed, 0 failed, 45 ignored across all host targets (library 1,821; `git_owner` audit child 44, run one test at a time) |
| host-release (90 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (522 s) | PASS: 1,514 passed, 0 failed, 36 ignored (library 1,287; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The change edits existing tests and adds none, so the counts equal those of
the #168 run at `85979437`.

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).

## Negative controls in T-A-WORK

Each is one replacement in a production SQL text; the check must report the
named violation (asserted in the test).

| Control | Replacement | Expected violation |
|---|---|---|
| `goals-key-cap-widened` | Goals page key guard `<=:key_cap` → `<=:key_cap+1` | `reads id past the cap of id` |
| `project-exists-version` | Project existence `id=?1` → `id=?1 AND version>=1` | `opens the table` |
| `project-exists-other-table` | Project existence also probes `goals` | `opens the table` |
| `goal-authority-version` | Goal authority existence adds `AND version=1` | `opens the table` |

## Mutations

Run by `.rrx/host/mut-125.py` (untracked helper). A mutant counts as caught
only if it compiles, its test runs, and the test fails at an assertion in the
test's own file; a mutant in that same file must also fail at its named
negative control's violation assertion (not its anchor-count assertion).

| Mutation | Test | Result |
|---|---|---|
| Goals reader skips rows with an unrepresentable key | `t_a_pure_and_noreconcile_success_and_refusal_preserve_state` | caught (`runtime/control/cockpit.rs` assertion) |
| Goals reader writes on its typed refusal | same | caught (`runtime/control/cockpit.rs` assertion) |
| The size-on-the-left branch of a size test decides against any operand | `t_a_work_bytecode_reads_sizes_before_values` | caught (`state/runtime/cockpit.rs` assertion, `goals-key-cap-widened`) |
| The index-only check is dropped | same | caught (`state/runtime/cockpit.rs` assertion, `project-exists-version`) |
| The index-only check sees only the probe's own table | same | caught (`state/runtime/cockpit.rs` assertion, `project-exists-other-table`) |
| The Goal authority flag is not index-only | same | caught (`state/runtime/cockpit.rs` assertion, `goal-authority-version`) |

## Limits

The bytecode walk decides a size test's over-cap branch when the other
operand holds a bound parameter. It does not tell a cap parameter from
another bound parameter (`:project`), and ignores the comparison's affinity.
A register written by an opcode missing from its write lists (in place, such
as `Cast`, `AddImm`, `MustBeInt`, `Affinity`, or into another register, such
as `Move`, `AggStep`, `AggFinal`, `IfNullRow`, `RowSetRead`) keeps every mark
it had (size, NULL, value, bound), even when real data now overwrites it.
Only `Copy` and `SCopy` carry a source register's marks to their target, so
a value moved by `Move` arrives without the source's value mark (the target
keeps whatever marks it already had). The output of a
function whose first argument (`P2`) holds a size is treated as a size. The production texts have none of these forms
(both reviewers checked them with `EXPLAIN`). The mutation covers only the
size-on-the-left branch, the form every production size test uses. Closing
these gaps (an allowlist of what keeps a mark, cap parameters by name)
is tracked in #133.
