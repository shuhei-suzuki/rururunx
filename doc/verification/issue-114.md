# Issue 114 — local verification

## `scripts/local-ci.sh` at `fbb2d0a8a8a9221dc6debe78deba5ca0bd119aef` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-09T22:36:16Z (UTC). macOS 27.2.1 (Darwin arm64), rustc 1.91.1, cargo 1.91.1, Docker 29.4.0.
- Linux image: `rust@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad`.
- `origin/main`: `b18cbf016a232b4e58fd503cf1f9c3a3912eeb2e` (contained in the commit).

| Step | Result |
| --- | --- |
| metadata, main-contained | PASS |
| host-fmt, host-clippy | PASS |
| host-test (`--no-fail-fast -- --test-threads=1`) | PASS, 5,247 s. All `test result` lines total 1,808 passed, 0 failed, 35 ignored (the library binary reports 1,517 passed, 29 ignored). Cargo-started harnesses and doctests account for 1,763 passed, 0 failed, 34 ignored. The `git_owner` audit child reports 44 passed, 0 failed, 1 ignored. The `codex_unavailable` child reports 1 passed, 0 failed, 0 ignored. |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container | PASS |
| linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test | PASS, 396 s. All `test result` lines total 1,226 passed, 0 failed, 27 ignored. Cargo-started harnesses and doctests account for 1,184 passed, 0 failed, 26 ignored. The `git_owner` audit child reports 41 passed, 0 failed, 1 ignored. The `codex_unavailable` child reports 1 passed, 0 failed, 0 ignored. |
| source-unchanged | PASS |

No other heavy job ran on the machine during this run.

## Earlier runs that did not pass

| Commit | Result | Cause and action |
| --- | --- | --- |
| `b81d3072` | FAIL: Linux `adapter` 18 of 19 (`runtime_shutdown_terminates_native_group_and_preserves_uncertain_reservation`, "fixture descendant still running: R"); every host step passed | The test sampled `ps` once right after a group `SIGKILL` sent without waiting. Fixed in `fbb2d0a8` (bounded wait until the process is gone or a zombie). The `adapter` binary then passed 20 of 20 runs on the host, and removing the group kill on drop still fails the test |
| `fbb2d0a8` (first run) | FAIL: host library 1,515 passed, 2 failed; Linux and every other step passed | Ran alongside another heavy build. `f_k2e_runtime_boundaries` ("cookie death unconfirmed: deadline") passed 5 of 5 single runs afterwards. The `git_owner` audit child test failed 2 of 5 single runs, both while another heavy job ran; the code is unchanged from `main`. Recorded as #139 |
