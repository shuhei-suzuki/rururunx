# #170 verification

Scope: the four tests added to `crates/rrx/src/cockpit/server/tests.rs`
(T1–T4 in `doc/design/issue-170-design.md`). The product code is not
changed.

## Host checks

Code SHA `d66b22c3a9f4aa434883a1ae9957504bde1360e2` (branch `fix/issue-170`,
after the second implementation review), macOS host (Apple M1 Max), rustc and
cargo 1.100.1. The checks and mutations below replace those recorded for the
earlier `e6b942f752b48a4939f7891156defd2db544bce0` and
`bd07d0a63a2c55508efcaf9d9c743bfaf81a426c`.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --locked -p rrx --all-targets -- -D warnings` | pass |
| `cargo test --locked -p rrx --lib -- cockpit::server::tests` | 65 passed, 0 failed, 0 ignored (the four new tests included) |

## `scripts/local-ci.sh` at `6824874356552d57440cb2ffcf93170d91d6c01b` (PASS)

The branch with the current `main` merged in, after `d72839e8` (a doc comment
of `close_client` only, from the third review).

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-22T10:33:15Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1,
  cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `5526e0e403ce82b1e449b06f33ac26444345b60e` (contained in the
  commit).
- Before the start: CPU used was 7.4% and 8.4% over 5 seconds, measured a
  minute apart, and no other heavy check ran on the machine.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4652 s) | PASS: 2,121 passed, 0 failed, 45 ignored across all host targets (library 1,825; `git_owner` audit child 44, run one test at a time) |
| host-release (101 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (507 s) | PASS: 1,518 passed, 0 failed, 36 ignored (library 1,291; `git_owner` audit child 41 at the default parallelism) |
| source-unchanged | PASS |

The library counts are four more than in the #125 run at `b59bf7fb`: the four
tests this change adds.

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).

## Mutations

The 38 mutants were run at `62053c7aa205b91b8f472b7e20cd63b38e7dc5c9`. The
next commit, `d66b22c3`, changes only `close_client` in the tests: it also
counts a transport error of a peer that has already dropped the connection
(broken pipe, reset, abort, unexpected EOF) as the end of the connection,
since the handler returns right after its close frame. That can only make a
case pass that failed inside `close_client`. In the run at `62053c7a`, one
mutant failed there (`run` checks the target before authentication, T1 at
`close_client` with a broken pipe); it was run again at `d66b22c3` and is
still caught by T2. Every other mutant failed outside `close_client`.

Run by an untracked helper in the worktree's ignored directory. It puts one mutation at a time into the product file, runs
`cargo test --locked -p rrx --lib` on the four tests, and writes the file's
original bytes back after each mutation. At the end, the SHA-256 of `ws.rs`,
`http.rs` and `authority.rs` under `crates/rrx/src/cockpit/server/` matched
their values from before the run (the hashes are compared at the end only,
not after each mutation). Before the first mutation and after the last one,
all four tests passed on the unchanged code.

A mutant counts as caught only if it compiles, the four tests run, and a test
fails at an assertion in `tests.rs`. All 38 mutants (the 31 from the design
and 7 added with the review fixes) compiled and were caught.

| Mutation | Failing test | Where it failed |
| --- | --- | --- |
| `upgrade` drops the duplicate check and uses the first pair | T1 | `<good>&<good>` gets `ready`, not `refused` |
| `upgrade` uses the last pair | T1 | `<good>&<good>` gets `ready` |
| `upgrade` skips a pair that does not parse | T1 | empty pair then `<good>` gets `ready` |
| `upgrade` falls back to `TargetToken([0; 32])` | T1 | the `resolves` count grows on the empty query |
| `upgrade` percent-decodes the value | T1 | `%31…` gets `ready` |
| `upgrade` strips a trailing `%20` | T1 | `<good>%20` gets `ready` |
| `upgrade` turns `+` into a space and trims | T1 | `<good>+` gets `ready` |
| `upgrade` cuts the value at `=` | T1 | `<good>=x` gets `ready` |
| `upgrade` percent-decodes the name | T1 | `%74arget_token=<good>` gets `ready` |
| `upgrade` compares the name ignoring case | T1 | `Target_Token=<good>` gets `ready` |
| `upgrade` finds `target_token=` inside a pair | T1 | `xtarget_token=<good>` gets `ready` |
| `upgrade` counts a bare `target_token` as a duplicate | T1 | reached case `<good>&target_token` gets `refused` |
| `run` checks the target before authentication | T2 | unissued token, empty query: a `refused` text arrives instead of the close frame |
| `run` calls `resolve_pane` before authentication | T2, T1 | the `resolves` count is not 0 (T2) and grows twice for one reached query (T1) |
| `run` closes an authentication failure with another code | T2 | close code |
| `run` closes an authentication failure with another reason | T2 | close reason |
| `run` reads a binary message as text | T2 | binary message: `ready` arrives instead of the close frame |
| `run` sends no close when the target is missing | T1 | the connection resets without a close handshake |
| `run` uses another code for `view_unavailable` | T1 | close code |
| `run` uses another reason for `view_unavailable` | T1 | close reason |
| `run` sends the close before `refused` | T1 | the first message is not a `refused` text |
| `run` sends `refused` with `invalid_input` | T1 | `reason` |
| `Refused` omits a `None` `delivery_id` | T1, T3 | the `delivery_id` field is missing |
| `read_loop` answers an unreadable message with `target_stale` | T3 | `reason` of the first malformed value |
| `read_loop` closes on an unreadable message | T3 | the connection resets without a close handshake |
| `read_loop` ignores an unreadable message | T3 | no reply within the timeout |
| `grant` no longer compares with the view's token | T3 | another target gets `grant`, not `refused` |
| `route` parses the Focus body before the session check | T4 | no bearer with a malformed body gets 400, not 401 |
| `Focus` defaults a missing `target_token` | T4 | the missing field is not 400 |
| Focus answers an unreadable body with 409 | T4 | status of the first malformed value |
| Focus answers an unreadable body with another error string | T4 | body of the first malformed value |
| `upgrade` takes the value of a name that matches ignoring case, while counting exact names | T1 | reached case `Target_Token=<other>&target_token=<good>` gets `refused` |
| WS replies are sent as binary messages | T1, T2, T3 | the first message is binary, not text |
| `run` revokes every session on each authentication failure | T2 | the control connection is closed with `auth_required` |
| `grant` uses the view's token when the requested one resolves | T3 | another target gets `grant`, not `refused` |
| `grant` drops the held grant when it refuses a token that is not the view's | T3 | input with the held grant is refused with `grant_required` |
| the `grant` reply leaves out `grant_id` | T3 | the first grant has no `grant_id` |
| `route` checks that the Focus body's `target_token` is a string before the session check | T4 | no bearer with a number body gets 400, not 401 |

The design listed "empty pair then `<good>`" as the case for the last-pair
mutant. It failed first on `<good>&<good>`, which T1 checks earlier; the
empty-then-good case would also fail, since the last pair is good.
