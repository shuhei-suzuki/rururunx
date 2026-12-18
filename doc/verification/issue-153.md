# Verification for #153

The shared private `/tmp` helper checks the parent, one name at a time, before it creates anything.

## Targeted checks and mutations (macOS host)

- Commit: `810f83d4873bd38230bc4d9a07c14ae14663c22e`. The next commit, `4a4d045b`, changes only a test comment and one line of the decision record.
- Date: 2026-12-15 (JST afternoon)
- Non-root UID
- Environment: `PATH` limited to the Rust toolchain and the system directories; the four GitHub token variables are not set. The worktree has its own build directory, and the `rrx` artifacts were removed before the run.

| Check | Command | Result |
| --- | --- | --- |
| clippy | `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| shared helper | `cargo test --locked -p rrx --lib private_tmp -- --test-threads=1` | 10 passed |
| control endpoint | `cargo test --locked -p rrx --lib cli::endpoint -- --test-threads=1` | 8 passed |

Each mutation was applied alone, and then restored byte for byte. After all of them, the worktree was clean. A mutation counts as caught when the `private_tmp` tests failed with it.

| Mutation | Result |
| --- | --- |
| M1: no parent check before creating | caught |
| M2: the reached directory need not be root-owned | caught |
| M3: the reached directory need not be sticky | caught |
| M4: no check of the directories on the way | caught |
| M5: the check runs after creating | caught |
| M6: a directory on the way need not be root-owned | caught |
| M7: a directory on the way may be writable by group or other | caught |
| M8: no check of the reached directory | caught |
| M9: `..` is accepted | caught |

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
