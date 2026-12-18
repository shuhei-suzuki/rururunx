# Verification for #148

The control endpoint prepares its socket directory with the shared owner-only `/tmp` helper.

## Targeted checks and mutations (macOS host)

- Commit: `262a4a315f602dc8729ea06c5df896cfa579bbd5`
- Date: 2026-12-14 (JST afternoon)
- umask `022`, non-root UID
- Environment: `PATH` limited to the Rust toolchain, Homebrew and the system directories; the four GitHub token variables are not set.

| Check | Command | Result |
| --- | --- | --- |
| fmt | `cargo fmt --all -- --check` | pass |
| clippy | `cargo clippy --locked --workspace --all-targets -- -D warnings` | pass |
| shared helper | `cargo test --locked -p rrx --lib private_tmp:: -- --test-threads=1` | 8 passed |
| control endpoint | `cargo test --locked -p rrx --lib cli::endpoint:: -- --test-threads=1` | 4 passed |
| daemon unit | `cargo build --locked -p rrx --bin rrx`, then `cargo test --locked -p rrx --lib cli::daemon:: -- --test-threads=1` | 4 passed |
| Runtime IPC directory | `cargo test --locked -p rrx --lib runtime_ipc_directory_satisfies_publication_contract -- --test-threads=1` | 1 passed |
| Codex native IPC directory | `cargo test --locked -p rrx --lib native_ipc_directory_is_owner_only -- --test-threads=1` | 1 passed |
| daemon integration | `cargo test --locked -p rrx --test daemon -- --test-threads=1` | 7 passed |
| runtime CLI integration | `cargo test --locked -p rrx --test runtime_cli -- --test-threads=1` | 14 passed |
| project API integration | `cargo test --locked -p rrx --test project_api -- --test-threads=1` | 9 passed |

The first run of the two daemon checks failed for setup reasons, not because of the change:

- The daemon unit tests start the compiled `rrx` binary, and `--lib` does not build it.
- The daemon integration test calls `lsof`, which was missing from the limited `PATH`.

After building the binary and adding `/usr/sbin` to `PATH`, both passed at the same commit.

Each mutation was applied alone, and then restored byte for byte. After each one, the worktree was clean.

A mutation counts as caught only if the target test ran once and failed on the assertion that guards the property.

| Mutation | Target test | Result |
| --- | --- | --- |
| P1: no removal after a failed protection | `private_tmp::tests::prepare_discards_unlistable_directory_after_protection_failure` | caught |
| P2: creation without an explicit mode | `private_tmp::tests::create_grants_no_group_or_other_access` | caught (umask `022`) |
| E1: `bind` creates the directory directly | `cli::endpoint::tests::bind_uses_the_prepared_private_socket_directory` | caught |
| O1: the observation records twice | `cli::endpoint::tests::bind_uses_the_prepared_private_socket_directory` | caught |

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.
