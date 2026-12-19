# Issue 117 verification record: cockpit requirements and design

## Branch and base

- Branch `feature/issue-117-cockpit`, based on `feature/issue-114-codex-mvp` at
  `ba268e5720c6148d408e1ae9ba1f98bde823bbcd` (owner decision 2026-11-27). The
  cockpit PR targets `main` only after #114 is merged (see «Integration with
  `main`» below).
- `feature/issue-114-codex-mvp` was pushed before its local CI run as a one-time
  exception against loss of unpublished work (owner decision 2026-11-27). No PR
  is opened for it until `scripts/local-ci.sh` passes. This is not a precedent.

## Design review

Documents: `doc/requirements/issue-117-cockpit-requirements.md`,
`doc/design/issue-117-cockpit-design.md`. Author Opus (high); reviewer Sol
(high), the non-author family. Earlier untracked rounds 1–3 reviewed the
draft and the rrxd projection design.

| Round | Revision | Result |
| --- | --- | --- |
| 4 | `063e38de` | Changes required: High 2, Medium 16, Low 2 |
| 5 | `40dfaea7` | Changes required: High 2, Medium 9, Low 3 |
| 5 fix confirmation | `fcb67b28` | Medium 6 and Low 2 confirmed; 9 items not yet sufficient |

Owner decisions recorded during review (2026-11-27):

- tmux: contact only servers that the operator admits with `rrx cockpit
  admit`, bound to the server generation. Hooks and aliases the user set on an
  admitted server, and replacement by a same-UID process, are accepted
  residual risks. B1 is measured and recorded, not a gate.
- The cockpit runs on the user's own Mac only, with no remote use. Defences
  against other sites in the same browser (other origins, other localhost
  ports, DNS rebinding) remain required. Defences against other OS users are
  kept to minimal limits and documented as residual risk.
- After round 5 reached the review limit, the design was frozen at
  `fcb67b28`. Remaining items are carried into implementation as acceptance
  conditions of the child Issues below and are checked again in the
  implementation reviews.

## Items carried into implementation

| Item | Condition to meet | Carried by |
| --- | --- | --- |
| R5-H1 | Refuse a socket directory whose ACL lets another UID search, add or delete. An `unadmit` before or during the first query prevents that query from starting or registering after the revocation completes | #120 |
| R5-H2 | Separate the in-lock delivery commit, the client spawn and revocation completion. After revocation: no new commit and no old client spawn. A disconnect reports `unknown` and never resends. Tests distinguish the tmux submission time from the recorder read time | #121, #123 |
| R5-M3 | P-G6 observes launch, activation and focus changes over the whole call, not only before and after. Script results are kept apart from product results. If a case cannot be produced or observed, stop at B3 | #118, #120 |
| R5-M4 | Length checks on Task keys, Project `root` and run paths do not read bodies or overflow pages in proportion to size, measured by a page-read counter. A mutation that reads the body before the length check fails | #119 |
| R5-M5 | On the final page the last candidate is returned. A last candidate that does not fit the byte budget is returned exactly once on the next page. §5.3 and §5.6 agree on the lookahead | #119 |
| R5-M7 | A refusal of the parent scope clears the stale child state and the human-wait count. They do not reappear from older rows, and come back only after a later successful read | #119 |
| R5-M9 | After `revoked` or close, the rendered view is cleared and old frames still queued for rendering are not drawn, including several written frames that were delayed | #121 |
| R5-M10 | Every limit that can change a qualification result, including `COCKPIT_WS_MESSAGE_BYTES`, is part of the qualification digest | #120, #121 |
| R5-M11 | A target or worktree change between the final re-observation and the rrxd commit of a Clear keeps the old record, or AC14 and T-BIND-CONFIRM state that boundary and the remaining race | #122 |
| R5-§17 | The long index key residual covers the first page, the continuation and comparisons during the scan, not only one continuation seek. AC3 holds separately for bodies and paths | #119 |

Items deferred to #124: holding and progress near the limits, the detail of
`unknown` reasons, and the frame-id history and Ghostty discover bounds.

## Real-machine status

The tmux, Ghostty and Chrome conditions and the product-path acceptance are
recorded in `doc/verification/issue-118.md`, `issue-120.md`, `issue-121.md`,
`issue-122.md`, `issue-122-assoc.md` and `issue-123.md`. Conditions marked
**not proven** there are not counted as passed.

## Integration with `main`

#114 was merged into `main` (PR #140). The branch then took in `main` up to
`4d6747cc9e6de1d0e06a3ad224487c3b3ddc0da5` (Rust 1.100.1) with a merge
commit and no conflicts. Rust 1.100 adds the clippy lint
`chunks_exact_to_as_chunks`, which failed on the target token parse in
`crates/rrx/src/cockpit/server/mod.rs`; `fcf40fe5` replaces `chunks_exact(2)`
with `as_chunks::<2>().0`, as `main` already does in
`execution/pipeline/review_snapshot.rs`.

| Check of `fcf40fe5` | Result |
| --- | --- |
| Review (Sol, high) of the change | Approved, no finding on the change. One Low on missing direct unit tests for rejected token input (pre-existing), recorded as #168 |
| `cargo fmt --all -- --check` and `cargo clippy --locked --workspace --all-targets -- -D warnings` on macOS | PASS |

## `scripts/local-ci.sh` at `fcf40fe5960f3d7ef2441a1fa948df55c65f0dd9` (PASS)

- Command: `bash scripts/local-ci.sh` from a clean worktree at the commit above.
- Started 2026-12-19T07:13:07Z. Darwin arm64 (Apple M1 Max), rustc 1.100.1,
  cargo 1.100.1, Docker 29.9.3.
- Linux image: `rust@sha256:197e079cca950a0a98a9f397bc58ba4a2f5880904437a92cd43c02bf42245401`.
  Versions in the container: rustc 1.100.1, cargo 1.100.1, rustfmt
  1.11.0-stable, clippy 0.1.100.
- `origin/main`: `4d6747cc9e6de1d0e06a3ad224487c3b3ddc0da5` (contained in the
  commit).
- Before the start: no rustup override, and none of the compiler, wrapper or
  target directory variables in the environment. The 1-minute load average
  was 9.8 a minute before the start and 23.2 at the start.

| Step | Result |
| --- | --- |
| metadata, main-contained, host-fmt, host-clippy | PASS |
| host-test (4718 s) | PASS: 2,115 passed, 0 failed, 45 ignored across all host targets (library 1,819; `git_owner` audit child 44, run one test at a time) |
| host-release (91 s) | PASS |
| linux-archive, linux-cache-setup, linux-image, linux-container, linux-setup, linux-components, linux-fmt, linux-clippy | PASS |
| linux-test (502 s) | PASS: 1,512 passed, 0 failed, 36 ignored (library 1,285; `git_owner` audit child 41 at the default parallelism). Tests gated to macOS do not build on Linux; 209 of the 226 `cockpit::` library tests ran there |
| source-unchanged | PASS |

The logs of clippy, the tests and the release build contain no compiler or
Cargo warning on macOS or Linux. The Linux test log has one warning line,
printed by Git in a test (`re-init: ignored --initial-branch=main`).

The real-tmux, Ghostty and Chrome tests are `#[ignore]` and run only through
`scripts/test-outside.sh`; they were not run again for this merge. The
installed tmux is now 3.8a, which is not in `TMUX_PROVEN_VERSIONS`; whether to
qualify it is #167.
