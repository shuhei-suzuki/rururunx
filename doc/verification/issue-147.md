# Issue 147 — local verification

Covers #147 on branch `fix/issue-147`.

## Full local run

Covered by the one full run of the nine batched issues, recorded in `doc/verification/issue-147-batch.md`.

## Targeted tests

Run on the macOS host with `--test-threads=1`.

| Check | `5f549597` | `478d0b45` (after merging `main` `25f901d4`) |
| --- | --- | --- |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS | PASS |
| `cargo fmt --all -- --check` | PASS | PASS |
| `adapter::grok::profile_tests::` | 8 passed | 8 passed |
| `adapter::grok::` (library) | 57 passed, 22 ignored | 57 passed, 22 ignored |
| `--test grok` | 16 passed, 2 ignored | 16 passed, 2 ignored |

## Mutations at `5f549597`

Each mutation changes one place in `crates/rrx/src/adapter/grok/mod.rs`. The test named runs, and the file is restored before the next mutation. A mutation counts as caught only when its test fails, not when the build fails. Merging `main` did not change this file.

| ID | Mutation | Test | Result |
| --- | --- | --- | --- |
| G1 | profile directory created without mode 0700 | `profile_directory_is_private_at_creation` | caught |
| G2 | no mode repair | `profile_directory_protection_restores_owner_permissions` | caught |
| G3 | first check follows links (`metadata`) | `profile_directory_protection_rejects_symlink_to_directory` | caught |
| G4 | type and owner check moved after the repair | `profile_directory_protection_rejects_symlink_to_directory` | caught |
| G5 | `agent.md` opened with create and truncate instead of `create_new` | `profile_write_preserves` | caught |
| G6 | `agent.md` written through links | `profile_write_preserves_symlink_and_its_target` | caught |
| G7 | final mode 0600 instead of 0400 | `new_profile_is_read_only_and_verifies` | caught |
| G8 | profile text changes | `profile_text_matches_saved_resume_digests` | caught |

The owner check and the re-check after repair need another user to observe and are not covered by tests. Under umask 077, the creation test cannot tell creation from repair.
