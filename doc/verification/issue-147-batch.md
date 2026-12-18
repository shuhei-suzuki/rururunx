# Verification for the batch of #111, #131, #147, #148, #149, #150, #152, #153 and #157

One full local run covers the nine fixes merged into `fix/issue-147-batch`. The targeted tests and mutations of each fix are in its own record (`doc/verification/issue-<number>.md`).

## `scripts/local-ci.sh` at `68f0a63f0845d15d03ff053e8ebeeb86e2447228` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-18T07:24:05Z. Darwin arm64 (Apple M1 Max), rustc 1.91.1, cargo 1.91.1, Docker 29.9.3. Command Line Tools 27.3.
- Linux image: `rust@sha256:867f1d1162913c401378a8504fb17fe2032c760dc316448766f150a130204aad`. The Docker VM had 4 CPUs and 8 GiB of memory.
- `origin/main`: `dfe8e702c7985a163f3ee1782ff9fde7f1009a9c` (contained in the commit).
- Just before the start: 1-minute load average 1.4, and no other Cargo process or container was running.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4519 s) | PASS: 1,839 passed, 0 failed, 35 ignored across all host targets (library 1,546; `git_owner` audit child 44, run one test at a time; `--test adapter` 21; `--test grok` 16) |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (482 s) | PASS: 1,256 passed, 0 failed, 27 ignored (library 1,031; `git_owner` audit child 41 at the default parallelism; `--test adapter` 21; `--test grok` 16) |
| source-unchanged | PASS |

## Earlier runs that are not records for this batch

- 2026-12-17, another Mac: host-test failed. Four Grok tests hit their 60 s limit while the 1-minute load average was about 40; each passed when run alone. In the run above, all 16 tests of `--test grok` passed.
- 2026-12-18T03:42:18Z, this Mac, same commit `68f0a63f`: no test ran. The host build could not link (the Command Line Tools executables were older than the SDK), and the Linux test build was killed for lack of memory in a 4 GiB Docker VM. Both were fixed before the run above.
