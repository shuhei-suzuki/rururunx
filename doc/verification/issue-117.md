# Issue 117 verification record: cockpit requirements and design

## Branch and base

- Branch `feature/issue-117-cockpit`, based on `feature/issue-114-codex-mvp` at
  `ba268e5720c6148d408e1ae9ba1f98bde823bbcd` (owner decision 2026-11-27). The
  cockpit PR targets `main` only after #114 is merged.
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

## Real-machine and local CI status

No tmux, Ghostty or Chrome condition has been run. This branch changes only
`doc/` relative to its base, so `scripts/local-ci.sh` is not required for it.
