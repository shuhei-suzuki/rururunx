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

The cockpit runs only on the operator's own Mac, for that operator. It is not
used remotely.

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
unsupported", "Ghostty unsupported", "server not admitted" or "view approximate"
is a valid safe runtime state of a build, but a build in that state does not
meet RC4/RC5 and the release is not accepted.

## 3. Scope

- A separate foreground process `rrx cockpit serve` (same `rrx` binary) that
  listens only on `127.0.0.1` and is a client of rrxd.
- Three new pure, paged, bounded rrxd read actions for the cockpit
  (`CockpitProjects`, `CockpitGoals`, `CockpitTasks`), and three binding
  actions (`TerminalBindingList`, `TerminalBindingSet`, `TerminalBindingClear`)
  with Store schema 18.
- Filesystem-only listing of tmux sockets in the default per-UID socket
  directory, and tmux commands, through one-shot `tmux -N` command clients
  only, to a server the operator admitted with `rrx cockpit admit` for its
  current generation.
- Viewing one tmux pane as whole-screen snapshot frames, and guarded input to
  exactly one pane after a per-connection browser grant.
- Listing and focusing regular Ghostty terminals through two fixed embedded
  scripts that address one qualified Ghostty process by its process id.
- Operator-confirmed terminal bindings, created and cleared only from the local
  CLI.
- `scripts/test-outside.sh` as the single entry for tests that need a socket
  outside the sandbox, tmux, Ghostty or Chrome.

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
- System waits (quota, capacity, resource, review scheduling, Workflow gates)
  as a displayed state (decision Q9).
- Custom tmux socket directories (`TMUX_TMPDIR`, `-S` elsewhere, `-L` outside
  the default directory).
- Inspecting or blocking hooks and command aliases that the operator set on an
  admitted tmux server (decision Q7).
- Protection against other OS users or other local processes beyond the minimal
  limits in AC12 and AC20 (decision Q8).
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
| Q6 | Limits and intervals in the design's constants table are start values, tuned only after P-T10 has been run and recorded. One exception: a limit MAY be lowered before P-T10 to meet a qualification condition (P-T9); the conditions that use that limit are then run again |
| Q7 | (Operator decision 2026-11-27.) The cockpit sends tmux commands only to a server the operator admitted with `rrx cockpit admit <socket-name>` from the same-UID CLI. An admission is bound to the socket name, its file identity and the server generation (socket path, pid, start time, version) seen at admission; any change ends it and a new admission is needed. Hooks and command aliases that the operator set on an admitted server can run when the cockpit sends commands; this is an accepted risk, shown to the operator at admission. B1 measures and records this; it is not a pass/fail gate. If the (client version, server version) pair is not in the proven list, nothing is sent after the first query. `rrx cockpit unadmit` completes only after commands in flight under the admission have ended |
| Q8 | The cockpit runs only on the operator's own Mac for that operator. Attacks from other sites in the same browser (other origins, other localhost ports, DNS rebinding) are in scope and keep the Host, Origin, authentication and grant defences. Other OS users and other local processes get only minimal defences (single-use short-lived launch code; caps on unauthenticated connections, read time and frame size); everything beyond is a documented residual risk (design §17) |
| Q9 | The displayed state is one of `active`, `waiting_for_human`, `stopped`, `failed`, `unknown`. For rrxd rows it is derived only from stored Goal and Task state and from a pipeline run whose Project, Goal and Task equal the row. System waits are not read and not shown. Missing, unreadable or over-limit inputs give `unknown` |

## 6. Acceptance criteria

### 6.1 rrxd and data

- AC1. The cockpit never calls `ProjectList`, `ProjectStatus`, `GoalTasks`,
  `ProjectGoals`, `TaskSessions`, `AttentionQueue`, `ResolveProject` or
  `GoalStatus`. Their behaviour and their tests are unchanged.
- AC2. The three cockpit readers write nothing (no Store row, event, audit row,
  owner change, Git or other subprocess, filesystem canonicalisation), on
  success and on every refusal.
- AC3. Every cockpit read request has a constant upper bound on index rows
  examined, bodies fetched, body bytes fetched and decoded bytes, independent of
  the Store size and of rows outside the requested scope; over-bound input
  yields an early typed refusal or a withheld field, never an unbounded scan.
  The bound is shown by work counters, not by a query plan or returned row
  count. Sizes of bodies, paths and keys are decided without reading their
  content: making stored bodies, `root` paths and run paths larger does not
  change the page reads of a request before a body is admitted.
- AC4. Paging returns every eligible row exactly once in ascending key order on
  a static Store, across byte cuts, runs of `Removed` rows, rows with an invalid
  key (including the empty key), version or body, and the lookahead row. Every
  invalid row is counted exactly once. The lookahead is the next stored row in
  key order, valid or not.
- AC5. A Goal or Task is shown `waiting_for_human` only from rrxd facts (Goal
  `WaitingHuman`, Task `WaitingHuman`, Task `WaitingApproval`, a pipeline run
  `held` whose Project, Goal and Task equal the row) or from a labelled
  terminal-text inference. System waits are never read, shown or counted as
  human waits. Every status shows the observed time of its scope. A status is
  `unknown` from the moment the cockpit receives a page (published or not)
  showing its scope or parent changed, refused or unreadable, or rrxd absent,
  unavailable or unreachable after an earlier successful read; it stays
  `unknown` until a read started after that moment completes. A row never read
  is `unknown`.
- AC6. Pipeline `held` Tasks and unresolved Tasks under terminal Goals are
  visible with their Goal and status. A pipeline Task's Phase is the kind of
  its latest step with that step's state; a `running` pipeline run is `active`
  only while its Goal is accepted and Analyzing or Running (a `Paused` Goal's
  running run is not `active`).
- AC7. Three boundaries, each with its own public contract:
  (a) rrxd projection: no `max_tasks` value, operation candidate, credential,
  environment value, rrxd token, native ref, Session body field, Record or
  audit data reaches any cockpit response or browser message;
  (b) authentication: the launch code and the view token appear only in the
  messages that carry them (URL fragment, `/api/session`, the WS auth message)
  and never in any other response, frame, error or log;
  (c) terminal display: a pane frame shows the screen text that tmux renders,
  including anything a program printed, after control-sequence sanitising; a
  frame carries an opaque target token and no socket path, process id or tmux
  object id. All external strings (titles, paths, names) are rendered as text
  in the browser and the CLI.
- AC8. Discovery outcomes are shown as `rrxd_absent`, `rrxd_unavailable`
  (anything before a valid rrxd identity, including a discovery timeout),
  `rrxd_unreachable` (a timeout or transport error after a valid identity), and
  per-scope `refused` / `too_large` / `unstable` / `truncated`, each from a
  defined source.

### 6.2 Terminals and browser

- AC9. No tmux command is sent to a server before the operator admitted it with
  `rrx cockpit admit` and confirmed the displayed warning, which states that
  the server's own hooks and aliases can run and can change what the cockpit's
  guards, operations and replies mean, and that a same-UID process can replace
  the socket between the cockpit's check and the connection. Before every
  later command, the socket directory MUST pass the ownership and mode check,
  and the socket file identity and the server generation MUST equal those of
  the admission; otherwise the admission ends and nothing is sent. After the
  first query, a server whose (client version, server version) pair is not
  proven receives nothing. After `rrx cockpit unadmit` reports completion, no
  command prepared under the ended admission starts. No command can start a
  server, attach, or use control mode.
- AC10. Input reaches only the granted pane identity; a stale identity, a
  synchronised pane, a pane in a mode, a dead pane, a new server generation, a
  revoked or replaced grant, a closed connection and an ended session are
  refused before dispatch. A revocation is reported complete only after every
  delivery of the revoked grants that had already started has an outcome
  (`accepted_by_tmux`, `refused` or `unknown`). Completion guarantees that no
  new delivery of those grants starts and that each started one is reported;
  it does not guarantee that tmux has finished with an `unknown` delivery,
  which may still be executed by tmux after completion, at most once, and is
  shown as "may still arrive". An uncertain dispatch is `unknown`, final and
  never replayed. Each reported outcome names its connection, so equal
  delivery ids on two connections are attributed correctly, and a late or
  repeated outcome never affects a newer grant or delivery.
- AC11. A frame is written to the browser only if the cockpit's final check
  before its write (one locked step that marks the write as started) passed
  while the view's session was live and its identity current. A revocation or
  identity change aborts a write marked before it, and its completion is
  reported only after that write has ended; a frame cut by the abort is never
  delivered. The browser renders nothing after `revoked` or the close, so a
  frame from a changed identity, or from a view whose session was revoked, is
  never rendered under the old target.
- AC12. Browser access needs a single-use launch code from the local CLI, with
  a short expiry; exchanging one code succeeds at most once, and input
  eligibility is fixed in the same step. Input needs an input-eligible session
  plus an explicit per-connection grant. Only the canonical origin
  `http://127.0.0.1:<port>` is served.
- AC13. Ghostty scripts address only the one qualified Ghostty process by its
  process id, never start Ghostty, never type text, and focus exactly the
  chosen terminal of the same process generation or report `stale` /
  `ambiguous`. That no focus happens when the pid has exited or belongs to
  another process or another Ghostty generation is shown by observation on the
  product script path, next to a positive control that focuses the chosen
  terminal; a `stale` reported after the run is not sufficient. Accepted
  exception: a Ghostty that takes over the same pid inside one script run and
  has restored the chosen terminal under the same id can have that terminal
  brought forward (design §17). A token from an earlier generation is
  refused before any script runs: the adapter unit tests count the scripts,
  and P-G4 shows the refusal on the real machine for restored terminals.
- AC14. Bindings are created and cleared only through the local CLI path, with
  compare-and-set on record id, version and target, and on the Project and Goal
  versions shown in the confirmation; the target and worktree are re-checked
  immediately before commit. This applies to clearing as to creating: if the
  Project or Goal version, the target or the worktree changed after the
  confirmation, the old record is kept. A same-UID process that sends a binding
  request to rrxd directly is treated like the CLI (same-UID trust, design
  §7.2).
- AC15. Bindings never affect admission, scheduling, occupancy, stop or
  settlement.
- AC20. Before authentication, the cockpit caps open connections, header read
  time and size, and WS message assembly; after authentication it caps pane
  output per frame, queued frames per view, pending browser input and delivery
  id state per connection. Each cap has a defined behaviour when reached, and a
  correct session keeps working while a synthetic slow client holds the
  unauthenticated slots it is allowed.

### 6.3 Evidence

- AC16. Every pre-qualification condition in the design (§18.3: B1–B3,
  P-T1–P-T14, P-G1–P-G7) has a recorded result in `doc/verification/` with tool
  versions, binary hashes, rrx commit and synthetic fixtures only, before the
  path it gates is enabled in any build. B1 is recorded from a valid run and
  gates nothing. The acceptance conditions (P-T10–P-T12, P-C1–P-C2, §18.4) are
  recorded on the product path before the release is accepted.
- AC17. The proven lists for tmux and Ghostty start empty and gain an entry
  only in the change that records its passing qualification. A tmux entry is
  the exact (client version, server version) pair that was tested, together
  with the digest of the final limit constants; records made with other
  constants do not count, and a build whose constants differ matches no entry.
  A restricted-input entry needs a recorded pass of every allowed byte and a
  refusal of every other byte through the product input path.
- AC18. Headed Chrome verification (design §18.4) is run on the product path of
  a build that contains the qualified versions, with screenshots of synthetic
  fixtures.
- AC19. `scripts/local-ci.sh` passes at the final SHA of each child Issue, and
  the regression set of the design's impact analysis is recorded.

## 7. Constraints

- rrxd stays the only Store writer. The cockpit holds no authoritative state.
- No request from the browser carries tmux command text, shell text, script
  text, a socket path, a pane ID, an executable path or an rrxd
  `ControlAction`.
- Every limit and interval is defined once as a named constant; tests refer to
  the constant.
- Tests that need a socket outside the sandbox, tmux, Ghostty or Chrome run only
  through the tracked `scripts/test-outside.sh` entry, under the entry rules of
  the design (§18.2). Tests that run Git on temporary repositories run in the
  ordinary `cargo test` entry inside the sandbox (design §19.5). Evidence uses
  synthetic fixtures only; no real session is captured.
- The repository is public: no secret, personal absolute path or real resource
  ID in tracked files or evidence.
- If a real-machine condition fails, the gated path stays disabled and the
  operator decides the next step (design §19.1). Nothing is reported as working
  without a recorded pass.

## 8. Accepted risks

Recorded in design §17 and shown where the operator acts:

- Hooks and command aliases of an admitted tmux server can run when the cockpit
  sends commands, and can change what its guards, operations and replies mean
  (Q7; shown by `rrx cockpit admit`).
- Same-UID processes are not defended against (they can already type into any
  pane). Other OS users get only the minimal defences of Q8. In particular, a
  same-UID process (or root) can replace a tmux socket in the UID's 0700 socket
  directory between the cockpit's last check and the connection; then the
  unguarded first query at admission, or a later guarded command, reaches the
  substitute server (design §10.2, §17). Other non-root users cannot, because
  the cockpit checks the directory's owner and mode and the sticky, root-owned
  `/tmp` before every command.
- A delivery reported `unknown` may still be executed by tmux after a
  revocation completes, at most once (design §9.5, §17).
- `active` means rrxd records a working state under a running accepted Goal; it
  does not show whether a system wait holds the Task (Q9).
