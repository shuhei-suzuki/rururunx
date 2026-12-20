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

**Not run yet.**

## Headed browser (AC5)

**Not run yet.**

## `scripts/local-ci.sh`

**Not run yet.**
