# Issue 117 requirements: local development cockpit

| Item | Value |
| --- | --- |
| Product requirement | `doc/requirements/product-requirements.md` §4.1a (unchanged by this Issue) |
| Design | `doc/design/issue-117-cockpit-design.md` |
| Baseline | `ba268e5720c6148d408e1ae9ba1f98bde823bbcd` |
| Child Issues | #118 real-machine pre-qualification, #119 rrxd projection and client sweep, #120 tmux and Ghostty adapters, #121 loopback server and UI, #122 association, state and bindings (schema 18), #123 real-machine acceptance |
| Verification state | Nothing has been run on a real tmux, Ghostty or Chrome. No tmux, Ghostty or browser behaviour is claimed to work until it is recorded as passing in `doc/verification/` |

Normative words are MUST / MUST NOT.

## 1. Purpose

On one Mac, one operator manages existing Claude Code and Codex terminal
sessions of two or more registered Projects from one loopback web dashboard,
without patrolling terminals. rrxd stays the only authority for Project, Goal
and Task state. Terminals found by the cockpit stay externally owned.

## 2. Release criteria (product requirement §4.1a, kept verbatim)

The first release is accepted only when all of the following work together on
one Mac. This Issue creates no exemption, partial acceptance or MVP subset of
them:

- RC1. Discover existing tmux sessions and regular Ghostty terminals. Group them
  by registered repository and worktree. Keep ambiguous matches visible for the
  operator to resolve.
- RC2. Show the linked Project, Goal, Phase and GitHub Issue. Display the
  association source as operator-confirmed, inferred or unknown. Show agent and
  model, branch, last activity, elapsed time and PR details when available.
- RC3. Surface active, waiting for human, stopped, failed and unknown states. A
  provider event can establish a wait. An inference from terminal text must be
  labelled as such.
- RC4. Open the existing tmux pane in the browser, display its output, and
  deliver intentional human input only to the chosen pane after authorization.
  The same session remains usable in Ghostty. For a regular Ghostty terminal,
  discover it and focus the exact terminal on demand.
- RC5. Serve the cockpit on loopback. Authenticate view access and authorize
  input per target. Test with two independent Projects and demonstrate that
  input reaches the intended pane, reconnecting preserves the session, and an
  unauthorized or stale target is refused.
- RC6. rrxd is the authority for Project, Goal and Task state. A detected
  session stays externally owned. Runtime launch, resume, stop and settlement
  require the existing proof of ownership.

A child Issue being merged does not satisfy any RC. "Input disabled", "tmux
unsupported", "Ghostty unsupported" or "view approximate" is a valid safe
runtime state of a build, but a build in that state does not meet RC4/RC5 and
the release is not accepted.

## 3. Scope

- A separate foreground process `rrx cockpit serve` (same `rrx` binary) that
  listens only on `127.0.0.1` and is a client of rrxd.
- Three new pure, paged, bounded rrxd read actions for the cockpit
  (`CockpitProjects`, `CockpitGoals`, `CockpitTasks`), and three binding
  actions (`TerminalBindingList`, `TerminalBindingSet`, `TerminalBindingClear`)
  with Store schema 18.
- Discovery and observation of tmux panes on the default per-UID socket
  directory, through one-shot `tmux -N` command clients only.
- Viewing one tmux pane as whole-screen snapshot frames, and guarded input to
  exactly one pane after a per-connection browser grant.
- Listing and focusing regular Ghostty terminals through two fixed embedded
  AppleScript files.
- Operator-confirmed terminal bindings, created and cleared only from the local
  CLI.
- `scripts/test-outside.sh` as the single entry for tests that need real
  processes, sockets, tmux, Ghostty or Chrome.

## 4. Non-scope

- GitHub sync or any GitHub call from the cockpit; PR details show
  `unavailable` (decision Q3).
- AI summaries or logging, notifications, auto-approval, mobile or remote
  access, a hosted UI.
- Launching, attaching to, resuming, stopping, signalling or settling any
  terminal or agent; starting a tmux server.
- Provider events for external sessions (decision Q4). Waits on external
  terminals come only from labelled inference or an operator binding.
- Model of a terminal or Session: `unavailable` in this version (decision Q2).
  `SessionView` is not widened.
- rrxd-owned Session listing in the dashboard (the cockpit does not read
  `TaskSessions`; design §5.1).
- Custom tmux socket directories (`TMUX_TMPDIR`, `-S` elsewhere, `-L` outside
  the default directory).
- Persisted delivery audit (decision Q5: memory ring only).
- Work-state import (#97) and full workflow dogfood (#16).

## 5. Decisions taken for this Issue

| # | Decision |
| --- | --- |
| Q1 | issue-81 R2.1 ("no TCP listener") scopes the rrxd control API. The cockpit is a separate same-UID client process and listens only on `127.0.0.1`. rrxd itself MUST NOT bind any AF_INET/AF_INET6 socket. The product-requirement sentence is proposed in the design (§21), not edited here |
| Q2 | Model shows `unavailable` in this version. `SessionView` is unchanged |
| Q3 | PR details show `unavailable` in this version |
| Q4 | Provider events for external sessions are not handled in this version |
| Q5 | The delivery record is a bounded memory ring only; nothing is persisted |
| Q6 | Limits and intervals in the design's constants table are start values, tuned only after P-T10 has been run and recorded |

## 6. Acceptance criteria

### 6.1 rrxd and data

- AC1. The cockpit never calls `ProjectList`, `ProjectStatus`, `GoalTasks`,
  `ProjectGoals`, `TaskSessions`, `AttentionQueue`, `ResolveProject` or
  `GoalStatus`. Their behaviour and their tests are unchanged.
- AC2. The three cockpit readers write nothing (no Store row, event, audit row,
  owner change, Git or other subprocess, filesystem canonicalisation), on
  success and on every refusal.
- AC3. Every cockpit read request has a constant upper bound on index rows
  examined, bodies decoded and decoded bytes, independent of the Store size;
  over-bound input yields an early typed refusal or a withheld field, never an
  unbounded scan. The bound is shown by a work counter, not by a query plan or
  returned row count.
- AC4. Paging returns every eligible row exactly once in ascending id order on a
  static Store, across byte cuts, runs of `Removed` rows and the lookahead row.
- AC5. A wait is shown as `waiting_for_human` only from rrxd facts
  (Goal `WaitingHuman`, Task `WaitingHuman`, Task `WaitingApproval`, pipeline
  `held`) or from a labelled terminal-text inference. System waits are never
  counted as human waits. "No wait" is shown only for a Task row read in the
  current freshness window; everything else is `unknown`.
- AC6. Pipeline `held` Tasks and unresolved Tasks under terminal Goals are
  visible with their Goal and wait.
- AC7. No `max_tasks` value, operation candidate, credential, environment value,
  token, native ref, Session body field, Record or audit data reaches any
  cockpit response or browser message.
- AC8. Discovery outcomes are shown as `rrxd_absent`, `rrxd_unavailable`,
  `rrxd_unreachable`, per-scope `refused` / `too_large` / `unstable`, each from
  a defined source.

### 6.2 Terminals and browser

- AC9. No tmux command is sent to a server that has not passed admission (B1).
  No command can start a server, attach, or use control mode.
- AC10. Input reaches only the granted pane identity; a stale identity, a
  synchronised pane, a pane in a mode, a dead pane, a new server generation, a
  revoked or replaced grant, a closed connection and an ended session are
  refused before dispatch. An uncertain dispatch is `unknown`, final and never
  replayed.
- AC11. A frame from a changed identity is never rendered under the old target.
- AC12. Browser access needs a launch code from the local CLI; input needs an
  input-eligible session plus an explicit per-connection grant. Only the
  canonical origin `http://127.0.0.1:<port>` is served.
- AC13. Ghostty scripts never launch Ghostty, never type text, and focus exactly
  the chosen terminal or report `stale` / `ambiguous`.
- AC14. Bindings are created and cleared only from the local CLI, with
  compare-and-set on record id and version, and a target and worktree re-check
  immediately before commit.
- AC15. Bindings never affect admission, scheduling, occupancy, stop or
  settlement.

### 6.3 Evidence

- AC16. Every real-machine condition in the design (§18.3) has a recorded result
  in `doc/verification/` with tool versions, binary hashes, rrx commit and
  synthetic fixtures only, before the path it gates is enabled.
- AC17. The proven-version lists for tmux and Ghostty start empty and gain a
  version only in the change that records its passing qualification.
- AC18. Headed Chrome verification (design §18.4) is run on the product path of
  a build that contains the qualified versions, with screenshots of synthetic
  fixtures.
- AC19. `scripts/local-ci.sh` passes at the final SHA of each child Issue, and
  the regression set of the design's impact analysis is recorded.

## 7. Constraints

- rrxd stays the only Store writer. The cockpit holds no authoritative state.
- No request from the browser carries tmux command text, shell text,
  AppleScript text, a socket path, a pane ID, an executable path or an rrxd
  `ControlAction`.
- Every limit and interval is defined once as a named constant; tests refer to
  the constant.
- Tests that need real processes, sockets, tmux, Ghostty or Chrome run only
  through the tracked `scripts/test-outside.sh` entry, under the entry rules of
  the design (§18.2). Evidence uses synthetic fixtures only; no real session is
  captured.
- The repository is public: no secret, personal absolute path or real resource
  ID in tracked files or evidence.
- If a real-machine condition fails, the gated path stays disabled and the
  operator decides the next step (design §19.1). Nothing is reported as working
  without a recorded pass.
