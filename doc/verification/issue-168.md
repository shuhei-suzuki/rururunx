# Issue #168 verification

The change adds two unit tests and three helpers in `crates/rrx/src/cockpit/server/tests.rs`. The product code is unchanged.

## Light checks at 956676d1 (macOS, M1 Max)

Run with `CARGO_INCREMENTAL=0`, `nice -n 10` and `-j 2`, with the four GitHub token variables removed. The checks ran on the working tree that was then committed unchanged as 956676d1. Later commits change only `doc/`.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked -p rrx --all-targets -j 2 -- -D warnings` | PASS, no warnings |
| `cargo test --locked -p rrx --lib -j 2 -- cockpit::server::tests::target_token_` | PASS, 2 passed, 0 failed, 1,858 filtered out |

## Mutations at 956676d1

The script ran both tests once before any mutation. It then applied each mutation alone to `crates/rrx/src/cockpit/server/mod.rs`, ran the same `cargo test` command, and wrote the original bytes back. It did not rerun the tests after each restore. After the last mutation it ran both tests again, and they passed. The restored file's SHA-256 matched the original (`21dbc98f…518647`). Every mutation run compiled and ran both tests.

The cases run in this order:

1. lengths (ascending)
2. single bytes (each position, each byte value in ascending order)
3. non-ASCII characters
4. surrounding whitespace
5. all-`0` and all-`f` tokens

The `Deserialize` test reads each case from a JSON value and then from JSON text, and calls `parse` for the expected value only after `Deserialize` accepts. Non-string JSON is read the same two ways. The first failing case is the one named in the table. Where both tests fail, the label is the `parse` test's, and the `Deserialize` test fails on the same case read from a value:

- An assertion carries the label with `from value` added (for example `length 0 from value`).
- A panic carries the same label (for example `byte 0x00 at 63: panicked`). These three panics happen inside `Deserialize`, which calls `parse`.
- A reference value mismatch fails on the reference read from a value.

| Mutation | `parse` test | `Deserialize` test | First failing case and reason |
| --- | --- | --- | --- |
| Remove the length check | FAILED | FAILED | `length 0` accepted (assertion) |
| Relax the length check to "non-empty and even" | FAILED | FAILED | `length 2` accepted (assertion) |
| Compare the length truncated to `u8` | FAILED | FAILED | `length 320` accepted (assertion) |
| Check only the first 63 bytes (`take(63)`) | FAILED | FAILED | `byte 0x00 at 63` panicked (subtract with overflow in decoding) |
| Allow `a`–`g` | FAILED | FAILED | `byte 0x67 at 0` accepted (assertion) |
| Allow any ASCII hex digit (`is_ascii_hexdigit`) | FAILED | FAILED | `byte 0x41 at 0` panicked (subtract with overflow) |
| Remove the character check | FAILED | FAILED | `byte 0x00 at 0` panicked (subtract with overflow) |
| Check characters with `chars()` and `is_numeric()` | FAILED | FAILED | `'١' at 0` accepted (assertion) |
| Drop `+ 10` for `a`–`f` | FAILED | FAILED | reference value mismatch (assertion) |
| Reverse the decoded byte order | FAILED | FAILED | reference value mismatch (assertion) |
| Refuse the all-zero value | FAILED | FAILED | `all 0` refused (assertion) |
| `Deserialize` trims before parsing | ok | FAILED | `leading space from value` accepted (assertion) |
| `Deserialize` trims tabs | ok | FAILED | `leading tab from value` accepted (assertion) |
| `Deserialize` strips a trailing CRLF | ok | FAILED | `trailing CRLF from value` accepted (assertion) |
| `Deserialize` maps a parse failure to an all-zero token | ok | FAILED | `length 0 from value` accepted (assertion) |
| `Deserialize` maps a non-string to 64 `0` digits | ok | FAILED | JSON `null` from value accepted (assertion) |
| `Deserialize` clears the top bit of the first byte | ok | FAILED | `byte 0x38 at 0 from value` differs from `parse` (assertion) |
| `Deserialize` as a Visitor that trims in `visit_str` but not in `visit_string` | ok | FAILED | `leading space from body` accepted (assertion) |
| `Deserialize` as a Visitor that also reads a number array as UTF-8 | ok | FAILED | the ASCII byte array of the reference from value accepted (assertion) |

## Reviews

- Design: Sol, 2 rounds. All findings fixed (Medium 4, Low 7).
- Implementation, round 1: Sol (diff) and Opus (security and contract) in parallel. Neither found Critical or High.
- Rounds 2–5: the reviewer that raised each finding checked its fix.
- Severities found:
  - Sol: Medium 4, Low 10 over three rounds.
  - Opus: Medium 1, Low 11, minor 3 over five rounds.
- All test and product-code findings are resolved.
- Pre-authentication responses: the design's description was wrong in two consecutive rounds. The design now keeps only the fact that the query token reaches `from_str` with no authentication check before it. The responses are left to #170, together with the query extraction and the per-route refusals.
- Last Opus check: one Low remained, a mismatch between the requirements and the design about what #170 covers. The requirements were aligned in the same commit as this record, with no further round.

## Full local CI

### `scripts/local-ci.sh` at `85979437044a1cc04310350055b69c553386cdeb` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-20T06:59:04Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1,
  cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `168a211d0b223a1a926d6ce2a960ea8353278671` (contained in the
  commit).
- Before the start: no rustup override, and none of the compiler, wrapper or
  target directory variables in the environment. The 1-minute load average
  was 3.0 ten minutes before the start and 4.4 at the start.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4732 s) | PASS: 2,117 passed, 0 failed, 45 ignored across all host targets (library 1,821; `git_owner` audit child 44, run one test at a time) |
| host-release (84 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (498 s) | PASS: 1,514 passed, 0 failed, 36 ignored (library 1,287; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The two new target token tests account for the increase over the #117 run at
`fcf40fe5` (host library 1,819, Linux library 1,285); the totals outside the
library are the same as in that run.

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).

An earlier attempt the same day was started from the main clone instead of
this worktree, so it checked `168a211d` without Cargo on its `PATH`; it is not
a run of this change and is not counted.
