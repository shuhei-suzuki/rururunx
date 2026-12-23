# Issue 142 verification

Show a tmux pane's `last_activity` as a local time
(`doc/requirements/issue-142-requirements.md`,
`doc/design/issue-142-design.md`). A step not run is reported as
**not run**, never as passed.

## Local Node checks of the page code

The test stack has no JavaScript runtime, so the behaviour of the changed page
code was checked with Node outside it. The scripts are kept with the work
records, not in the repository; their hashes are below.

Common fields: macOS `Darwin 27.2.0`, Node `v24.24.0`, `cockpit.js` as of
`902a0d74f2464cc9ba826dd82220b18b526519e6` (unchanged since; SHA-256
`bba5780e426579a9ddb1f079a3f273f2d7d8125393099e86a66cfbf7792243e7`), compared
with `main` at `5526e0e403ce82b1e449b06f33ac26444345b60e`.

| Check | Script SHA-256 | Result |
| --- | --- | --- |
| `epoch-clock-check.mjs`: `epochClock` loaded from the source, for 1798000000, 0, 1, the bound `8.64e12`, bound + 1, -1, 1.5, `2^53`, the string `"1798000000"` and `null` | `0ae8fc8b901bce33c2cb0a7ef42f522952f77da9cfbad215ff2852eefbd11397` | 10 of 10 pass: positive safe integers up to the bound are local times; 0 and every other value keep their text |
| `fields-diff.mjs`: `terminalFields` and `currentTerminal` with their helpers, loaded from `main` and from the branch, for the same 10 rows (`inferred`, `runtime` and `ambiguous` values, `unavailable`, `unknown`, missing field, value past the bound, value 0, stale row, tmux server row) | `a7b8d667c455a3b4e6fddafa2674ed03e4f563429886caf067523ebb9f876c19` | all pass: same field names in the same order and every field identical, except a `last_activity` value, which is the old text with the number replaced by its local time; the stale row shows `unavailable (observation_stale)` |
| `node-mutate.mjs`: 10 mutations of a copy of `cockpit.js`, each counted as caught only by a judged `FAIL` line | `b8cbc57544babc8716aa7927f318808218c330c91cb73ca0a947cb52bb3aa7fc` | 10 of 10 caught (table below) |

| Mutation | `epoch-clock-check` | `fields-diff` |
| --- | --- | --- |
| `||` in place of the first `&&` | FAIL | FAIL |
| safe-integer guard dropped | FAIL | pass |
| sign guard dropped | FAIL | FAIL |
| 0 let through (`>= 0`) | FAIL | FAIL |
| bound dropped | FAIL | FAIL |
| bound in milliseconds | FAIL | FAIL |
| `clock(seconds)` (no `* 1000`) | error before judging | FAIL |
| formatter not passed to `last_activity` | pass | FAIL |
| formatter on `elapsed_seconds` | pass | FAIL |
| format applied to the source kind | pass | FAIL |

Example line: `last_activity · 1/15/2027, 4:43:20 PM (inferred ·
pane_last_output_time · 1/15/2027, 4:59:59 PM)` (locale `en-US`, time zone
of the machine).

## Rust tests and mutations

The Rust source-shape test
`cockpit::server::tests::browser::terminal_last_activity_is_shown_as_a_local_time`
was run on `1089847854e312e333eac15cdcde3491defe5c39`, clean tree, from
2026-12-23T10:37Z to 10:48Z. A script kept with the work records (SHA-256
`80b7d03d261794fe86608869002e015b0b2d2b49f929a3ff44fc9261e4e11ddf`) applied each
mutation to `cockpit.js`, ran that one test, and restored the file; the file's
SHA-256 matched
`bba5780e426579a9ddb1f079a3f273f2d7d8125393099e86a66cfbf7792243e7` after the
run.

| Run | Result |
| --- | --- |
| baseline before | pass |
| formatter not passed to `last_activity` | caught (the field list check) |
| `last_activity` moved back into the shared field list | caught (`terminalFields renders last_activity once`) |
| safe-integer guard dropped | caught (`epochClock lacks Number.isSafeInteger(seconds)`) |
| sign guard dropped | caught (`epochClock lacks seconds>0`) |
| bound guard dropped | caught (`epochClock lacks seconds<=MAX_DATE_SECONDS`) |
| 0 let through (`>= 0`) | caught (`epochClock lacks seconds>0`) |
| bound changed | caught (the bound value check) |
| baseline after | pass |

7 of 7 mutations caught; both baselines pass.

Two more mutations check the count of `last_activity` in the raw card body,
added for the second and third re-reviews. They were run with the same test on
`7a511d140bca1cae7c31e757cac57cb6d0d7bede` (the same `cockpit.js`, SHA-256
`bba5780e426579a9ddb1f079a3f273f2d7d8125393099e86a66cfbf7792243e7`), clean
tree, from about 2026-12-23T21:59Z to 22:05Z, by the same script with these two
added (SHA-256
`387d1bc4264920d74b337a59d4adea6879d874e2fdeeb8afba331aaa3e44fff5`); the file's
SHA-256 matched after the run.

| Run | Result |
| --- | --- |
| baseline before | pass |
| a second `last_activity` field, its name in backquotes | caught (`terminalFields renders last_activity once`) |
| the same, after a `// }` comment line in the body | caught (`terminalFields renders last_activity once`) |
| baseline after | pass |

2 of 2 mutations caught; both baselines pass.

## Headed browser (AC5)

**Not proven.** The owner chose to record AC5 as not proven
(question `142-1223-2`, answer a). Follow-up: #167.

- Entry: `/bin/bash scripts/test-outside.sh cockpit-accept` on
  `1089847854e312e333eac15cdcde3491defe5c39`, clean tree, from
  2026-12-23T11:25:20Z. macOS `Darwin 27.2.0`.
  - tmux 3.8a SHA-256
    `493727cd856ce1ffb57d4f66dcf6d7b26ffe894a3518b3b0fd64c6a57d3ea2a0`
  - harness SHA-256
    `b71f9e3f8d5253267dfb88b7fa72b0b79cfb206ddbc2a1b2f7c26ee1753df400`
  - release `rrx` SHA-256
    `7572310e1a1fcaa09cea485dcaa9109ab14e4b6bfb38132c7f876894adc51ed7`
- Passed: the release override, fixture-not-admitted, and the refusal of an
  unproven tmux (`client_unsupported`).
- The product-path versions reported tmux as `unproven` (client and server
  3.8a), so no pane could be admitted and the page never showed a
  `last_activity` row. The fixture reached its 30-minute timeout; P-T10 and
  P-T11 are `not_proven`.
- Cleanup: the temporary directory was gone, the cockpit port no longer
  listened, and no tmux process was left.
- The browser that was offered for the check is not on the machine that ran
  the cockpit, so it could not reach `127.0.0.1`; the launch code was never
  used.

The page behaviour itself is covered by the Node checks and the Rust
source-shape test above.

## `scripts/local-ci.sh` at `a4a6c84c115707cf09dcff2c03acd0ac6a770cdc` (PASS)

The code is the same as at `1089847854e312e333eac15cdcde3491defe5c39`; the
commit after it changes only `doc/verification/`.

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-23T18:27:40Z, ended 2026-12-23T19:56:17Z. Darwin arm64
  (Apple M1 Max), rustc 1.100.1, cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `e6e369ba1bf8ef31d4d7f91f2c7e0f2164b34881` (contained in the
  commit).
- Before the start: CPU used was 8.8% and 6.9% over 5 seconds, measured a
  minute apart.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4738 s) | PASS: 2,123 passed, 0 failed, 45 ignored across all host targets (library 1,827; `git_owner` audit child 44, run one test at a time) |
| host-release | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (499 s) | PASS: 1,520 passed, 0 failed, 36 ignored (library 1,293; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).
