# rururunx Architecture

Proposed native-execution policy: see [result protection](agent-execution.md).
It supersedes conflicting ownership/live-worktree prerequisites only when the
new profile is implemented; historical/current implementation sections below
remain baseline descriptions, not acceptance of that proposal.

**Status:** Draft
**Scope:** MVP master architecture

## 1. Architectural goal

rururunx is a thin local workflow runtime around native coding agents.

It must coordinate agents without becoming another agent framework. Executor work should travel through the shortest practical path:

```text
User / Workflow
      ↓
   Scheduler
      ↓
 Agent Adapter
      ↓
 Native Agent CLI
```

Additional LLM calls are reserved for explicit review, approval, classification, or consultation steps.

## 2. Main components

```text
                   ┌──────────────────┐
                   │   CLI / TUI      │
                   └────────┬─────────┘
                            │
                    ┌───────▼────────┐
                    │ Project Mgr    │
                    └───────┬────────┘
                            │
                    ┌───────▼────────┐
                    │ Goal Manager   │
                    └───────┬────────┘
                            │
                    ┌───────▼────────┐
                    │ Task Manager   │
                    └───────┬────────┘
                            │
              ┌─────────────▼─────────────┐
              │ Workflow Engine / FSM     │
              └───────┬─────────┬─────────┘
                      │         │
             ┌────────▼───┐ ┌───▼────────────┐
             │ Scheduler  │ │ Approval Broker │
             └──────┬─────┘ └──────┬─────────┘
                    │              │
             ┌──────▼──────────────▼──────┐
             │      Agent Registry         │
             │ + Adapter Capability Map    │
             └──────┬──────────────┬───────┘
                    │
             ┌──────▼───────────────┐
             │ Context Efficiency   │
             │ Map / Pack / Condense│
             └──────────────────────┘
                    │              │
           ┌────────▼───┐     ┌────▼────────┐
           │ Executors  │     │ Reviewers   │
           └────────────┘     └─────────────┘

      ┌──────────────────────────────────────┐
      │ Local State / Audit / Event Journal  │
      └──────────────────────────────────────┘

      ┌──────────────────────────────────────┐
      │ Git / Worktree / Project Rule Layer  │
      └──────────────────────────────────────┘
```

## 3. Component responsibilities

### CLI / TUI

Owns user interaction only.

Responsibilities:

- start consultation or development tasks
- show active tasks and phase/state
- display human-attention queue
- attach to native agent sessions
- request stop/resume/review actions

The TUI must not become a proprietary replacement chat interface.

### Cockpit read projection

rrxd serves control protocol 16 over a same-UID Unix socket and binds no TCP
listener. The protocol exposes the pure, bounded, paged readers
`CockpitProjects`, `CockpitGoals` and `CockpitTasks` to the cockpit. rrxd derives
Goal and Task status from stored state and scope-matched pipeline runs within
the reader's transaction.

The cockpit client sweeps these scopes over one connection at a time. It reads
one page per turn in round-robin order and alternates turns with the selected
Project's scopes when those scopes have work. A sweep starts a new turn only
before its deadline; a started turn runs to the end of its discovery and
request timeouts, so a slow rrxd still advances and a sweep can outlast its
deadline by one turn.

Each scope holds two generations in a bounded in-memory snapshot: the
published chain and the chain being read. Each generation keeps the count caps
(Projects, Goals per Project and in total, Tasks in total), so the snapshot
holds at most twice the capped rows, and both generations together stay within
the snapshot byte cap. A chain is published when its last page has no cursor.
A page that takes a chain past its scope's own count cap ends it: the rows
within the cap are published and the scope is marked `truncated`. The cut
itself makes no status unknown. A status that is already unknown (a parent
that does not match, or a change seen after the chain's first page) stays
unknown after that publication, until a later chain whose first page is newer
than the change completes with a matching parent. When rows that other scopes
hold leave a global count cap (Goals or Tasks in total) too little room, so
that the chain would hold fewer rows than the published chain, the chain being
read is discarded instead: the published chain stays as the last observation,
the scope is marked `truncated`, and a later chain replaces it once the cap has
room. A page that would take the snapshot past its byte cap discards the chain
being read and marks the scope `truncated` with unknown statuses; the published
chain stays as the last observation. Publishing a chain keeps the child scopes
of the rows it still lists and drops the others.

A published chain carries the observation time of its first page. A newer page
that shows a row changed or unreadable, a newer parent observation, or a read
failure makes statuses unknown before a chain completes. A parent refusal also
clears stale child statuses and human-wait counts until a later successful
read restores them. A change of rrxd instance or epoch clears the snapshot and
starts the sweep at Projects.

### Cockpit terminal bindings

rrxd stores a terminal identity and its observed worktree together with the
associated Project, optional Goal and optional Issue. The identity includes
the tmux server and pane generation or the Ghostty process generation and
terminal ID. The worktree key includes the Git common directory, Git directory,
canonical root, device and inode, and sorted base root commits. The binding is
association metadata. Input grants, admission, scheduling, occupancy, stop and
settlement are independent of it.

The same-UID control API accepts `TerminalBindingSet`, `TerminalBindingClear`
and `TerminalBindingList`. Both writes require the current instance and epoch,
a non-nil request ID and a current Store owner. rrxd trusts the peer's terminal
and worktree observations and compares the repository identity against the
stored Project. The cockpit HTTP surface has no binding mutation route.

The browser shows an eight-character base32 candidate code for an observed
live terminal without a verifying binding. The cockpit draws the code from OS
randomness and associates it with one observed identity for
`CANDIDATE_CODE_TTL` (ten minutes). A code takes only the reply room left
after the terminal rows and their stored binding values. Codes are process-local and grant no
terminal authority. Redisplay within the TTL uses the same code and deadline.
The process keeps at most `COCKPIT_CANDIDATES` live codes and remembers up to
`COCKPIT_ISSUED_CANDIDATE_CODES` issued codes to prevent reuse.

`rrx cockpit bind <candidate> --project <name-or-id> [--goal <id>] [--issue <n>]`
and `rrx cockpit unbind <binding-id> --expected <version>` use the private
cockpit socket. The directory is mode 0700, the socket is mode 0600 and both
peers check the other's UID. The cockpit reads fresh Project and Goal
versions through `CockpitProjects` and `CockpitGoals`, and the binding
preimage through `TerminalBindingList`. Those reads are bounded by time and
bytes and tied to one rrxd service identity. The cockpit escapes the same
control and format characters in the observed values as the browser before
computing the SHA-256 digest of the confirmation text. The CLI checks the
text for raw display controls, verifies the digest, prints both and reads
an explicit `y` on terminal stdin with terminal stderr. The cockpit repeats
the reads after the answer.
A different digest or rrxd identity, or a failed re-check, returns
`changed_while_confirming` before any write. Otherwise it sends the displayed
versions to rrxd.

tmux re-observation uses a guarded pane list through the adapter's current
admission. Ghostty re-observation lists a freshly scanned generation that
Discover previously observed, with the generation checked before and after
the script. Native arguments come from adapter observations. Saved terminal
and worktree identities serve as comparison data. In Clear, a terminal found
gone at both observations can be cleared. `gone` needs positive evidence of
absence. A guarded tmux list can establish that the matching live pane is
absent, including when the matching row reports an exited pane. An exited
pane displays any attached binding as stale when the binding list is current.
A tmux target is also gone when its socket file is missing, or when the file
remains and a connect proves that no server answers there. A Ghostty
target is gone when its stored process generation has ended: the PID is
absent, or it now belongs to another user, start time or executable. A PID
whose executable or identity cannot be read is `target_unreadable`, not
gone, and no Clear is sent. The Project and optional Goal must
still supply versions through the projection. A native change between the
last observation and the rrxd transaction can still race a Clear. rrxd checks
the stored preimage and versions within the transaction.

The bind and unbind confirmations resolve the terminal's worktree with the
same association classifier as the terminal polls: the same worker cap, the
same in-flight claim per working directory and the same Git home. The
confirmation text names the observed WorktreeKey. When the key cannot be
read, it names the typed reason, the reported working directory, either its
canonical path or why that path could not be resolved, and `git_location`:
every location identity Git returned (worktree root, Git directory, common
directory, and the root's device and inode), or `not_returned`. Git's
location stays in the text whether or not the base history was read, so a
worktree replaced at the same path changes the digest. The cockpit
canonicalizes a working directory only inside a Registered Project root.

- Set checks the version of the Registered Project, the ownership and version
  of the optional Goal, and equality of the common directory and base root
  commits. `Absent` requires a free target. `Record` requires the exact live
  binding ID, version, target key and Project.
- Set refuses with `terminal_binding_too_large` when the stored target key or
  body would exceed `TERMINAL_BINDING_SET_BYTES` (128 KiB less 64 bytes) or
  the binding's one-row List page would not fit. List returns such a binding
  as a value before and after its Clear, and a Clear naming its target key
  fits the 1 MiB request limit at any JSON escaping.
- Clear checks the exact live binding ID, version, target key and Project. It
  checks the current Project version and the exact optional Goal and its
  current version. A stored body that cannot be read or decoded refuses as a
  changed preimage. Clear retains the row and its confirmation time and marks
  it cleared. Every successful write advances the version of an existing row.
- `ProjectRemove` soft-clears every Live binding of that Project in the same
  transaction that marks the Project Removed: each row is marked cleared and
  its version advances, its body and confirmation time are retained, and
  List still returns it. A refused removal clears nothing. A later Set may
  bind the same target again.
- List seeks in binding ID order. It uses the Project index for scoped pages
  and the primary key for the global page. The cursor epoch is checked before
  any Project or binding row is read; the cursor key must exist in the scope.
  Pages include live and cleared records within bounded scan, decode and
  response budgets. A stored value that is oversized is withheld as too
  large without reading its text. Stored text that is not valid UTF-8, or a
  body that does not decode or match its columns, withholds that row as
  invalid; later rows are still returned.

CAS failures return typed reasons and preserve the preimage. rrxd's writes
run in one immediate transaction, with no terminal or filesystem probe.

### Cockpit listener and browser authority

The cockpit runs in the foreground as a separate rrxd client and serves HTTP/1
on `127.0.0.1` at a configured or OS-assigned port. The listener verifies its
bound address. The TCP and private Unix listeners retry interrupted and aborted
accepts and back off briefly when descriptors, socket buffers or memory are
exhausted. Other accept errors end the server. Browser requests use the exact
loopback host and port. A Host refusal returns 421 with a fixed body and omits
the build identifier. JSON APIs require POST, the canonical Origin and the
current build identifier.
Overview reads a page of the published in-memory snapshot while the sweep
continues independently. Static assets are embedded and responses carry
`Cache-Control: no-store` and a same-origin Content Security Policy.

The cockpit CLI uses a private Unix socket with same-UID peer checks. `open`
issues a short-lived, single-use launch code in the canonical URL's fragment.
Exchanging the code consumes it and fixes the new session's input eligibility
in the same locked transition. In-memory digests represent launch codes and
view tokens. `revoke --all` clears unexchanged launch codes in the same locked
transition as session revocation. A pending `open` for a cleared code receives
the expiration reply. Sessions expire after 30 minutes without a token
authentication, view open, grant request or input commit attempt that reaches
the live-session check, and after 12 hours regardless of activity. Passive
frame delivery does not reset the idle deadline. WebSockets
require the current build subprotocol and a view token in the first message
within the authentication timeout. The listener caps all connections and
unauthenticated connections separately and bounds header and message reads.

A connection holds a slot of the unauthenticated budget from its accept until
a request carries a valid view token or its WebSocket authenticates. It closes
when that does not happen within the header timeout of the accept; the
timeout covers the wait for the first byte, the wait between requests and the
WebSocket upgrade. Authentication succeeds only before that deadline: a valid
token checked at or after it fails, whether the request or the deadline timer
is processed first. The close frame for a refused or oversized first
WebSocket message is not awaited past the deadline. A response to a request without a valid view token closes
its connection, also on a connection that authenticated before, and a
WebSocket upgrade is accepted only on a connection that has not authenticated.
When the unauthenticated budget is full, a new connection displaces the oldest
unauthenticated connection that has not sent a request with the canonical
Origin. Connections that have sent one are not displaced; when only such
connections remain, the new connection is refused. The listener writes only
response heads that carry the response policy, so a malformed request that the
HTTP parser answers itself ends without a response.

A pane connection binds one opaque target token. An input-eligible session
can request a connection-specific grant against a fresh frame of that pane.
One authority mutex orders grant changes, delivery commits and view
invalidation. A separate start gate orders client spawn against invalidation.
Revocation waits for committed delivery outcomes and in-progress frame writes.
A delivery is started at its final check, which holds the start gate and is
followed by the client spawn under the same gate. Revocation and other
invalidations take the start gate, so they come either before the final check
(no client starts) or after the spawn (the outcome is awaited). When the
reading or writing side of a pane connection ends, the authority records the
disconnect at once, without the start gate and before the transport is
dropped. A disconnect is not a cancellation: a start whose final check follows
it refuses, and a delivery whose final check preceded it is started; its
client stops and the delivery resolves `unknown`, even when the terminal
accepts the bytes afterwards.
An uncertain delivery is recorded as `unknown` and input is never resent.
Deliveries are kept in a bounded memory ring without input bytes. A view has
one queued frame, and revocation aborts a frame write in progress.
Ghostty Discover and Focus share a one-second interval per session. Requests
inside that interval receive HTTP 429 (`rate_limited`) before calling the
backend. A call that returns a backend refusal still consumes the interval.

### Cockpit tmux adapter

The cockpit lists same-UID, single-link sockets in the UID's 0700 directory
under the canonical root-owned sticky temporary directory. A directory with
an ACL or an unreadable ACL check is refused. On macOS the ACL check is a
`/bin/ls` child with bounded output and the tmux command deadline, whose
stderr shares the output pipe; async paths run the socket checks on a
blocking thread. A local Unix datagram lookup
distinguishes a stale socket pathname without opening a tmux stream or sending
a command. The first authenticated overview page carries the socket names
and terminal display metadata within half the overview byte budget. When
entries do not fit, the list ends with a `terminals_partial` item that
counts the omitted entries, and the page says the list is partial. Each
terminal row carries its observation time and the observation TTL. The page
shows a row whose TTL has passed as `unknown (observation_stale)` without a
View button. It rechecks the drawn rows every second, independently of
overview reads, so this also holds while reads are pending, failing or
dropped, and a View click rechecks the TTL. The server row of an admitted
server whose latest listing was unavailable, including the first listing
after admission, carries the reason `observation_unavailable`.

The private CLI socket handles `admit` and `unadmit`. Admission checks the
fixed client version against the build's pin table. The CLI prints the fixed
hook, alias and socket-swap warning on stderr and waits for `y` with both
stdin and stderr attached to terminals. The `y` is an operator prompt. The
private socket authorizes peers by UID alone, so any same-UID process can
confirm an admission. This grants nothing beyond the tmux access that
process already has.

The cockpit rechecks the directory and socket before the first query and records
the returned generation only if the bind path, client/server pair and
limits digest match. If the CLI disconnects after confirming, the query
can finish. A registered generation is listed as `admitted`. On failure
the listing shows `admission_failed` even if the socket disappears, until
the bounded admission registry reuses the slot. Pending tickets and
admissions are process-local.
The identity includes the device and inode of both the directory and the
socket entry, plus the entry's birth time or, where birth time is
unavailable, its ctime. On filesystems using the fallback, a ctime change
expires the admission. Equal timestamps on inode reuse and replacement
between the filesystem check and connection remain possible.
A pane listing row that does not fit the call marker, field count or grammar
makes the whole listing of that server `observation_unavailable`
(fail-closed). Anyone who can create a directory whose name holds a newline
or tab (the author of a cloned repository or an archive, for example) can
therefore stop the observation of every pane of that server while the
operator's shell sits in it; nothing is misrouted and the admission stays.
A socket, directory or client executable change or a proven refusal of the
generation guard expires the admission. A proven refusal of the pane guard
stops only that snapshot, tail or input with `target_stale`; other panes of
the same generation stay usable. Unadmit invalidates matching views and waits for their
delivery, frame-write and adapter client barriers before listing the delivery
outcomes. It can cancel pending first contact or prevent an in-flight first
contact from registering. Unadmit reports `not_admitted` when the name has
no admission and preserves the `expired` reason for an expired entry.

Each tmux command runs a one-shot `-N -S` client with fixed argv, cleared
environment, working directory `/`, bounded output and a deadline. The
version check also runs from `/`. The client starts through std's
spawn; a launch error means no process ran. A blocking collector owns every
launched client from the launch: it reads the bounded output and waits for
the exit, and at the deadline or on stop kills the client before waiting. A
command's admission flight ends only after that wait. After first contact, every
closed template runs inside an `if-shell -F` whose condition holds only the
admitted generation terms (version, socket path, server pid and start time);
its FALSE branch prints the nonce line `refused-generation`. The list
template's operation sits directly in that TRUE branch. The identity,
snapshot, tail and input templates nest a second `if-shell -F -t <pane>`
there, with the pane identity terms (and, for input, the synchronization,
mode and input-off terms) single-quoted as its condition, the operation
between the begin and end nonce lines in its TRUE brace block and the nonce
line `refused-pane` in its FALSE brace block. Each `list-panes` row starts
with the call's nonce row marker; one row without it, with surplus fields or
outside the fixed grammar makes that whole listing unavailable without
expiring the admission or keeping the previous observation. A launch error
after the admission commit is a refusal: nothing was sent, a first contact
registers nothing, and the command is not retried. After a launch, a lost
result or the deadline is an unknown reply and is not resent. Background observation lists panes and scans a bounded portion of
the visible screen of known agents. The cockpit holds the latest observation
and derived rule result. Screen captures retain printable text, newline and
SGR. Browser target tokens are process-keyed HMACs of the complete pane
identity. Input preparation checks the qualified byte set, builds the
guarded invocation and rechecks the filesystem before the Authority start
gate. The final Authority check still commits the delivery under that gate,
and the prepared operation commits the admission before spawning the client.
An incomplete proof yields an unknown outcome.

The shipped tmux version and last-output qualification lists are empty, so
terminal sessions cannot be admitted. Socket inventory remains available.
The public page receives display fields and opaque tokens.

### Cockpit Ghostty adapter

On macOS, explicit Discover enumerates processes with libproc and reads bundle
metadata with CoreFoundation. A candidate must match the caller's effective
UID, the canonical bundle executable layout and the Ghostty bundle identifier.
A plausible candidate with unreadable or unstable metadata is skipped.
Discover reports the count as `skipped.reason = unreadable_candidate`.
An initial identity read refused with `EPERM` is treated as a foreign
process and excluded from the count.
A failed process inventory is `unobservable`. Multiple verified generations
of proven versions are `ambiguous_instances`.

For one proven generation, the adapter runs one of two embedded JXA scripts
by PID through `/usr/bin/osascript -l JavaScript - <pid> [<id>]`. A pipe supplies
the body on stdin. The child has a 45-second deadline for the Automation
dialog and a 1 MiB stdout cap. The adapter checks the generation before and
after the child. A generation change returns `target_stale` and discards the
reply. Each successful Discover refreshes the display title and working
directory. A browser token refers to a validated terminal ID in that process
generation and is bound to the authenticated session that received it. It
becomes stale on relaunch and unusable when that session ends.

Only Discover may attempt the first scripting event. Focus requires a token
from Discover and a fresh PID-addressed Automation preflight with prompting
disabled. Discover still lists readable terminals when candidates are
skipped. Focus returns `unreadable_candidate` until a Discover succeeds
with no skipped candidates. The preflight calls the safe macOS API in
`rrx-process-tracker` on a worker thread inside the `rrx` process. Missing or
denied consent returns `consent_required`. Focus waits at most 45 seconds
for the query and returns `unavailable` on timeout. A stalled native query
can keep its worker occupied, in which case subsequent queries return
`unavailable`. Discover can use the inventory while the worker is running.
The preflight and JXA child are separate calls, so product qualification must
verify caller attribution and consent transitions. The HTTP routes keep the
per-session interval. The adapter serializes its scripts independently of
the server's Authority lock.

Both HTTP routes check the session before the blocking call and again after
it returns. A session revoked or expired in between receives `unauthorized`
with no titles, directories or tokens. Focus also checks the session just
before it starts the child; that check takes the Authority lock briefly and
releases it before the child starts.

Remaining risk: nothing stops a prompt inside the `osascript` event itself.
The preflight is a point-in-time check, followed by a generation read and the
child's start. If consent returns to unset in that gap (the operator resets
it after the preflight passed), the Focus event can show the Automation
prompt. The same holds if macOS attributes the preflight and the child's
event to different callers, so that the preflight's answer does not describe
the event. Qualification covers a kept token after consent was withdrawn
before the Focus, not a change inside the gap.

Automation consent is granted to the calling app that started
`rrx cockpit serve`. Every process started from that app can script Ghostty
under the grant, including using Ghostty's input verbs. When the cockpit
runs inside Ghostty, the sender and target can be the same app.

The shipped Ghostty proven-version list is empty pending B3 and P-G1–P-G7.
An unproven instance reports `unsupported_version` from process detection.
Terminal listing and focus require a proven version. Other platforms return
`terminal_disabled`.

### Cockpit worktree association and terminal state

Association uses the pane working directories from the admitted tmux
inventory and the working directories from each explicit Ghostty Discover.
Every poll computes its result from scratch: no Git result, key or
association is kept for a later poll. Each poll runs in a worker thread of
its own. The caller waits at most `COCKPIT_ASSOC_TIMEOUT` and at most
`COCKPIT_ASSOC_WORKERS` workers run at once, a stuck one included. A poll
that cannot start reports `association_busy`, and one that is not answered
in time reports `association_timeout`. A late worker's result is dropped.
tmux replaces every pane's association with each poll's result; after a
poll that did not finish, every pane shows that reason and no older value.
Ghostty shows the reason on every terminal.

A working directory is a Git input only when it lies inside the canonical
`root` of a Registered Project. The check compares path components of the
reported directory with each root, before any filesystem or Git call; a
relative path or a `..` component is never inside. A directory outside
every root is `unregistered` (or `unknown (projects_incomplete)` when the
Project list is incomplete), and its worktree and branch are
`unknown (outside_project_roots)`. Ghostty terminal output can set the
reported working directory through OSC 7.

The location probe runs `git rev-parse`, canonicalizes the three paths Git
prints and stats the canonical worktree root once for its device and inode.
Immediately after the probe, one function checks all three canonical paths.
The worktree root must lie inside a Registered Project root. The Git
directory and common Git directory must each lie inside a Registered Project
root, unless the common Git directory equals a Registered Project's stored
`repository.common_dir`. That match allows repositories registered with
`--separate-git-dir`. A failed check gives the same
`outside_project_roots` result before further filesystem access, a HEAD or
history read, or publication of the worktree path or ID.

Workers share only the set of paths whose filesystem or Git work has started
and not returned, and the worker count, through short locks never held across
Git or the filesystem. A working directory or Task path in that set is
skipped by other polls. The terminals of a skipped working directory show
`unknown (association_busy)`, so one directory that never returns holds one
worker at most.

The worker probes distinct working directories with fixed `/usr/bin/git`
argv. The Git child has a cleared environment, the private cockpit directory
as HOME, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, no optional
locks, no prompts, `GIT_NO_LAZY_FETCH=1` and an empty `GIT_ALLOW_PROTOCOL`.
The bounded child collector owns, kills on timeout and reaps each Git child.
One poll shares `COCKPIT_GIT_TIMEOUT` and `COCKPIT_GIT_PROBES_PER_POLL`
invocations across its directories, and a later poll starts at the next
directory. Each directory costs one
`rev-parse --show-toplevel --git-common-dir --git-dir` call. Each distinct
`(common_dir, base)` among the candidate Projects costs two calls in the
poll: `for-each-ref --format=%(refname)%00%(objectname) refs/heads/<base>`,
which lists the stored ref names, and `rev-list --max-parents=0 <object ID>
--` on the object ID of the one listed name that is byte for byte
`refs/heads/<base>`. No other ref stands in for a missing branch: neither
one that revision lookup would complete the name to (such as
`refs/tags/refs/heads/<base>`) nor a branch whose name differs only in case,
which a case-insensitive filesystem opens for the requested name. Its
Project is then `unknown (git_history_unavailable)`. Two Projects in distinct
repositories with three worktrees take seven invocations. A base name
reaches Git only if it passes the `check-ref-format` branch rules, checked
without Git, and only as the full `refs/heads/<base>`. The terminal branch is
read from the worktree's own `<git_dir>/HEAD` file, at most one branch name
long: `ref: refs/heads/<name>` gives that name; any other content, such as a
detached HEAD, makes only the branch `unknown`. The location and the Project
match never depend on HEAD.

The probe relies on Git's repository owner check, which refuses a repository
owned by another user because HOME holds no `safe.directory`, and on the
empty `GIT_ALLOW_PROTOCOL`, which refuses every transport, including a lazy
fetch from a promisor remote. The argv reads neither the index nor the work
tree and runs no hook or `core.fsmonitor` program. The cockpit needs Git
2.35.2 or later (the owner check); `GIT_NO_LAZY_FETCH` takes effect from Git
2.44, and earlier Git relies on the empty protocol list alone.

A worktree observation records its canonical root, root device and inode,
Git directory, common Git directory and the sorted root-commit set for each
read base branch. A Registered Project matches when its projected common
directory and root-commit set both agree. A completed lookup with zero
matches shows `unregistered`. Several matches show `ambiguous` with their
count and Project IDs. A lookup that could not read every candidate base
history shows `unknown`. A binding stores the worktree key of its Project
(location and base root commits). A probe compared with a stored key is
`mismatch` when the common directory or the base history differs, `moved`
when the worktree root, its device and inode, or its Git directory differs,
and unverified when it did not read that history.

Worktree attribution reads current published Task locations from the rrxd
projection. A scope-equal pipeline run supplies its Task's location, branch
and phase. A projected directory matches an observed root by device and
inode, including paths that resolve through a symlink. The projection marks
whether every Task row of every readable Project's Goals was read; a withheld
row, a withheld location, an invalidated row or an unread or truncated Goals
or Tasks scope clears the mark, and then every worktree's Tasks show
`unknown (tasks_incomplete)`. A poll stats at most `COCKPIT_ASSOC_STATS`
distinct Task paths before the Git deadline. If any path is not resolved, the
worktree's Tasks show `unknown (task_paths_incomplete)`. One matching Task
provides the worktree's runtime Goal, Phase, Issue and branch. Several Tasks
are `ambiguous` with their count. For a terminal, a verifying Live binding
supplies its Goal and Issue as `operator_confirmed`. A Task of that Project
and Goal at the same verified worktree root supplies Task and Phase as
`runtime` when it is the only match. Multiple matches yield `ambiguous`
with candidates and zero matches yield `unknown`.

The cockpit refreshes its Live binding display from `TerminalBindingList`.
For attribution, it computes the key from the current raw terminal identity
and checks the freshly probed WorktreeKey against the binding's stored key.
A matching record with an unverified target or key shows `stale`, as does
an unobserved record or the former binding of a reused terminal slot. The
stale view carries the previous worktree, the available current values and
the target comparison result. Native target identifiers stay out of the
browser. tmux refreshes through the guarded overview poll and Ghostty through
Discover.

Each terminal shows exactly one binding state: `operator_confirmed` (target
and worktree verified in this observation), `stale` (stored and current
values) or `unknown` (a typed reason, with the stored values when a row was
read). "No binding" is shown only when the last complete List had no row for
the target and no commit changed it since. Before the first complete List
every terminal is `unknown (binding_list_not_read)`. A List that fails or
returns an unreadable row keeps the last complete rows, and every row and
every terminal shows `unknown` (`binding_list_unavailable` or
`binding_list_partial`) until a complete List. A bind or unbind commit
marks only its target `unknown (binding_changed)`; a List that began before
the commit does not replace that mark. Issue numbers go to the page as
decimal strings, in the stored and current values. The page applies the
same rule to tmux and Ghostty rows. Once a row's observation TTL has passed,
the page drops each Ghostty row's association and shows its binding `stale`
with that reason (or `unknown` when it had none). The shown Ghostty list is
the last complete state. A Discover that returns no terminal list (a refusal,
a network failure, an unreadable reply or `429`) replaces only the shown rows
of the bindings its `stale_bindings` carries and adds carried rows not yet
shown; every other shown row stays with its stored Goal and Issue, `stale` or
`unknown` for that reason, and its terminal rows lose their associations. A
successful Discover replaces the list, except that when its `stale_bindings`
is partial each shown binding it does not carry stays as a `stale` or
`unknown` row with reason `stale_bindings_partial`. No shown binding leaves
the page without a replacement row until a complete reply; only the end of
the session clears the list. The server sets `stale_bindings_partial: true`
on a Discover reply or refusal whose `stale_bindings` stopped at
`COCKPIT_OVERVIEW_PAGE_BYTES`. The page draws a tmux overview's
`terminal_binding` rows (bindings of no shown pane) in the terminals list
with their stored values, `stale` or `unknown`. A Ghostty Discover reply
carries `observed_at_ms` and `observation_ttl_ms` when it carries
associations.

The rrxd sweep numbers its association input with an epoch that changes only
when that input changes: a Project, a Task location, field or version, an
invalidation or an rrxd failure. Each association records the epoch it read.
The sweep builds each `/api/overview` reply in one step from one snapshot: it
takes that snapshot's epoch, builds the terminal rows with it, then builds
the page. A Discover compares with the epoch read after its poll. An
association from another epoch shows no value from it: Project and worktree
Tasks show `unknown` with the current reason (`rrxd_absent`,
`rrxd_unavailable`, `rrxd_unreachable` or `projection_changed`). The
Git-derived worktree and branch stay. Values return with the first
association computed from the current input.

Each matched worktree has a server-side identity, `worktree_id`, derived
from its root's device and inode. The page groups terminals and links them to
their worktree's candidate row by this identity, never by a path string.
Terminals without one are grouped by their labels and reasons. A terminal
row reserves its association summary and its brief binding before any
association or binding detail. The summary keeps each label, reason,
candidate count and the `worktree_id`, and the operator-confirmed Project,
Goal and Issue values; it carries no path, Task or Phase value. The brief
binding keeps the binding ID, version, state, reason and the stored Project,
Goal and Issue, and names `overview_byte_limit` in `detail` when paths or
keys are left out. In a tmux overview, every pane row is reserved first,
then the brief binding row of each binding of no shown pane, then candidate
codes from what is left: a code is issued only when it fits, so it never
takes the room of a terminal row or its stored values. Ghostty Discover
reserves every terminal's summary and brief binding before its codes. The
remaining terminal budget is then taken in this order. First,
one pass reserves one `worktree` row per worktree with several candidates,
taking the worktrees in ascending size of their row with path and candidate
Task IDs (`listed_by_task_id`), then by `worktree_id`. Each worktree takes
that row whole if it fits, otherwise its row with identity, count and
`overview_byte_limit` if that fits, otherwise no row. Then each terminal's
full association of at most `COCKPIT_TERMINAL_ASSOC_BYTES`, or else its
summary with the prefix of its candidate Task IDs that fits, the cut list
and Phase naming `overview_byte_limit`; then each row that carries Task
IDs, with candidate fields instead; then each terminal's full binding view
in place of its brief one, if the difference fits; then the bindings of no
shown terminal: in tmux each reserved brief row becomes full if the
difference fits, and in Ghostty each is full or else brief. A binding detail
never takes the room of another terminal's row. Rows are sent in
`worktree_id` order. Because the lists are tried smallest first, once one
does not fit no later one does, so every count-only row is reserved after
every list that fits: neither a count-only row nor a terminal detail ever
takes the room of a row's Task IDs. A list can still be cut when the
smaller lists reserved before it use the room. A terminal names
`listed_on_worktree_row` only when its worktree's row is in the same reply; when that row does not fit, it names
`overview_byte_limit` with the count. In a tmux overview the page describes
a Task listed by ID from the Task with that ID in the same overview read. A
Ghostty Discover reply carries no Tasks, so the page shows its candidates
listed by ID as the ID alone and never joins them with an overview. Each
terminal shows its own `worktree tasks` field, including the ambiguity and
count. The page refreshes an open view's header
from each overview. A pane that is missing or expired there shows no fields.

Background tmux observation uses the guarded pane list and the guarded
visible-screen template even when no pane view is open. The pane list
includes `pane_in_mode`, the number of modes the pane is in. The
visible-screen template reads `#{pane_in_mode}` with `display-message` in
the same guarded command as `capture-pane`, and its first reply line is that
count. A pane that the list or the capture shows in a mode (any non-zero
count: copy mode or another) shows the mode screen, so its capture is not
used and no wait is inferred from it. A count that is not a number affects
only its pane: the list keeps the pane, and a capture with such a line is
`tail_unavailable`. Only the latest matching rule ID and observation time
are kept. A later screen without a match clears that wait. A proven dead pane
with an exit code is `stopped` or `failed`. A qualified recent output
timestamp supports `active`. The page labels these terminal states and their
rules as `inferred`. A missing, failed or expired observation yields
`unknown`. A pane's last activity (`#{pane_last_output_time}`, whole seconds
since the epoch) is shown as a local date and time with its source label; 0
and any value that is not a valid date are shown as they are. Runtime waits
stay in the rrxd projection and are counted there.
Ghostty provides a working directory for association. Its agent, activity and
elapsed time are `unavailable`.

Stated bounds and remaining limits:

- A stat, Git or filesystem call that never returns keeps its worker slot.
  Once `COCKPIT_ASSOC_WORKERS` slots are held by distinct stuck directories,
  every poll reports `association_busy`.
- A skipped Task path keeps every worktree's Tasks `unknown` while its stat
  runs; a skipped Task row keeps them `unknown` until it is read.
- An existing outward symlink or gitfile inside a Registered Project root can
  lead the location probe outside every root. Its `git rev-parse`, path
  canonicalization and worktree root stat can trigger an automount. The
  cockpit discards locations that fail the path checks before reading HEAD
  or base history or publishing the worktree path or ID.
- With a large history, each poll runs `rev-list --max-parents=0` once per
  `(common_dir, base)` up to the shared Git deadline. When the history keeps
  reaching that deadline, the Project stays `unknown (git_history_unavailable)`.
- A worktree row whose candidate Task IDs exceed what is left of the reply
  after the terminal rows and the smaller lists reserved before it (several
  thousand Tasks in one worktree, or many crowded worktrees) shows only the
  count and `overview_byte_limit`, or no row when that does not fit either.
- Several distinct working directories each cost one location call, so a
  poll with more than `COCKPIT_GIT_PROBES_PER_POLL` minus the two calls per
  base history it needs shows `unknown (git_probe_budget)` for the rest; the
  next poll starts elsewhere.

### Cockpit page

`GET /` returns the page with the build identifier in a `meta` element. The
page loads only the closed asset list below; any other path under `/assets/`
is not found and another method is not allowed. Assets need no token, pass the
Host check first and close their connection.

| Path | Content |
| --- | --- |
| `/assets/cockpit.js`, `/assets/cockpit.css` | The app |
| `/assets/vendor/xterm-5.5.0/xterm.js`, `xterm.css`, `LICENSE` | xterm.js 5.5.0 (`@xterm/xterm`), unchanged, no addons |

The page has no inline script, inline style or event attribute. The app
inserts external UI strings as text. It shows every C0, DEL and C1 character
as `\xNN` and every bidi and zero-width format character as `\u{NNNN}`
(lower-case hex, at least four digits). Under `style-src 'self'`,
the page carries the xterm.js DOM renderer rules in `cockpit.css`, builds the
palette classes as a constructed stylesheet, and rewrites direct SGR colours
to palette colours. xterm.js otherwise uses `<style>` elements and inline
style attributes.

The page reads the launch code from the URL fragment, removes the fragment
before setting up the page or exchanging the code, and keeps the view token
in memory only. `pagehide`, logout, `401` and `reload_required` forget the
token and advance the session generation. Every HTTP reply and timer changes the
page only while the generation it started in is current. `pagehide` ends the
session on the server, also one whose exchange was still in flight. Logout
copies the deliveries in flight in the tab at the click, sends the end
request and holds the connected view (no drawing, no input) until the reply.
It lists the union of the copied deliveries, those in `revoked` and those in
the reply; each shows its confirmed outcome (`delivery` or `refused` on the
view, `revoked` or the reply) or that it may still arrive. A delivery copied
at the click is never shown as absent, in any order of arrival. After the
reply the view ends; while a copied delivery has no outcome, its connection
is kept for at most 10 seconds and its late results update only that list.
A failed end request is shown as unconfirmed. The page polls the overview
with one poll at a time, the next one starting an interval after the
previous ended. Each poll reads one snapshot from its first page until the
page without `next`, at most the pages of a full snapshot plus one
(`COCKPIT_SNAPSHOT_BYTES / COCKPIT_OVERVIEW_PAGE_BYTES` rounded up, plus one);
a larger snapshot is shown as partial. No cursor is kept between polls. A
later page that begins with the Projects scope belongs to another revision:
the poll's rows are dropped and the shown snapshot stays, so rows of two
revisions are never combined. It shows Projects, Goals and Tasks grouped by known worktree with status,
reason, observation time and age, read time, rrxd banners, scope issues,
invalid rows and withheld reasons; Tasks without a known worktree are listed
apart and are never `ambiguous`. A failed read keeps the last page with its
age. Agent, model and PR are `unavailable`. Terminal entries appear when the
overview lists them; the disabled terminal backend lists none.

A pane view is one WebSocket with the build subprotocol and the token as its
first message. Frames are drawn with xterm.js, with link activation disabled.
Each view has a generation. `revoked`, the close, logout, `pagehide` and
opening another view end it, drop the queued frame, dispose the terminal and
clear the screen. Every WebSocket event, render and write-completion
callback checks the generation. A frame is
drawn only if its generation is current immediately before drawing, and
counts as shown (for the grant button and `seen_frame_id`) only when
xterm.js has parsed its write. Input needs an input-eligible session, a shown
frame and a grant confirmed in a dialog that shows the target and focuses
Cancel by default. Grants have their own generation, so a `grant` reply that
arrives after Revoke or after the grant ended is ignored. A paste containing
any C0 control other than tab, DEL or any C1 control needs an additional
confirmation that identifies the presence of control characters. This
includes CR and LF. Keystrokes use the grant without this paste confirmation.
One delivery is in flight at a time. Bytes typed meanwhile wait in memory,
tagged with their grant, up to the session's limit. The page drops them with
a visible count when the grant changes or ends, also
across a switch to another view. Ghostty Discover and Focus show their typed
result.

### Project Manager

Owns registered repository/workspace identity and project-scoped configuration.

Responsibilities:

- persistent Project registry
- canonical repository/workspace identity
- project rules/source-of-truth references
- project-scoped Goal/Task lookup
- worktree namespace
- project concurrency policy
- cross-project isolation guarantees

See `multi-project-runtime.md`.

### Goal Manager

Owns persistent long-running objectives above Tasks.

Responsibilities:

- Goal objective / completion criteria / constraints
- Goal state and audit history
- Task DAG and dependency readiness
- follow-up Task proposals
- continuous Goal loop
- Goal-level Context Pack
- Goal completion evaluation
- pause/resume/cancel/recovery
- provider-native goal references as optional adapter hints

See `goal-runtime.md`.

### Task Manager

Owns Task identity and lifecycle metadata.

Responsibilities:

- create/load/update Task
- associate Issue, branch, worktree, workflow and agents
- expose Task snapshot to CLI/TUI
- preserve Task identity across runtime restart

### Workflow Engine

Owns phase ordering and gates.

Responsibilities:

- QUICK / STANDARD / STRICT
- project-specific workflow overrides
- dynamic workflow escalation
- required review phases
- required verification phases
- merge/cleanup gates
- state transitions

### Scheduler

Owns runnable work.

Responsibilities:

- concurrency limit
- executor/reviewer scheduling
- background parallel review
- retries/timeouts
- waiting state detection
- task priority
- resume after process/runtime restart

### Agent Registry / Adapter layer

Owns native-agent integration.

Responsibilities:

- configured agents
- capability discovery
- launch/attach/resume
- structured review/approval request/response where supported
- process/session identity

### Approval Broker

Owns permission decisions.

Responsibilities:

1. normalize approval request
2. deterministic policy decision
3. choose cross-agent reviewer(s)
4. aggregate reviewer decision
5. escalate unresolved/high-risk decisions to human
6. audit all decisions

### Review Engine

Owns review sets and review rounds.

Responsibilities:

- select 1, 2, 3, or more configured reviewers
- run reviewers concurrently where possible
- support completion policy: `all`, `quorum`, `any`
- support N-of-M quorum
- preserve individual findings
- coordinate verify → fix → commit → re-review rounds
- enforce review-time worktree lock where configured

### Context Efficiency Layer

Owns context selection and token-efficiency artifacts without becoming a new planning agent.

Responsibilities:

- repository map/context index
- versioned Task Context Pack
- progressive rule/skill loading
- conversation condensation/checkpoints
- deterministic Review Bundles
- delta-based re-review context
- provider cache-awareness metadata
- token/cost telemetry when available

Correctness and safety take precedence over token savings. Agents can request context expansion when selected context is insufficient.

See `context-efficiency.md`.

### Git / Worktree Manager

Responsibilities:

- create task worktree/branch
- verify protected-branch rules
- detect dirty state
- lock immutable review worktrees
- track HEAD used by each review
- remove worktree and merged local branch at completion

### Local State / Event Journal

Recommended MVP implementation: **Rust** runtime with SQLite plus append-only logical events.

Rust is the fixed MVP implementation language for the core CLI/runtime. The implementation should favor low startup latency, low idle overhead, async process supervision, reliable PTY handling, and single-binary distribution where practical.

Persist:

- Goal snapshot / Task DAG / completion criteria
- Task snapshot
- workflow/state
- agent sessions
- worktree/branch
- review sets/rounds
- pending approvals
- decision/audit events
- recovery metadata

## 4. Goal and Task state model

Goal state is defined in `goal-runtime.md` and sits above Task state.

### Task state

Minimum states:

```text
CREATED
CONSULTING
PLANNING
IMPLEMENTING
TESTING
WAITING_APPROVAL
WAITING_REVIEW
REVIEWING
FIXING
WAITING_HUMAN
READY_FOR_PR
PR_CREATED
MERGED
FAILED
COMPLETED
CANCELLED
```

Workflow phases and process state are related but should not be encoded as one fragile enum. The implementation should keep a Task state plus phase-specific metadata.

## 5. Parallelism model

The Runtime schedules across multiple Projects. A Goal exposes dependency-ready Tasks inside one Project, and the global Scheduler selects runnable Tasks across Projects.

The unit of parallel execution is a Task, not a terminal window.

Scheduler resource scopes include Runtime-global, Project, Agent/provider, Goal dependency readiness, and reviewer availability.

```text
Task
 ├─ worktree
 ├─ branch
 ├─ executor session
 ├─ review set(s)
 └─ approval queue
```

MVP target: at least four simultaneous independent Tasks.

Within one Task, review agents may also run in parallel.

## 6. Review model

A Review Set contains:

- review phase
- immutable target revision
- reviewer list
- completion policy
- quorum when applicable
- model/effort requirements
- findings/results
- round number

Examples:

```yaml
reviewers: [claude, codex]
completion: all
```

```yaml
reviewers: [claude, codex, grok]
completion: quorum
quorum: 2
```

Triple review is a preset, not an architectural primitive.

## 7. Worktree locking

A review that depends on immutable HEAD creates a logical write lock for that Task worktree.

The runtime must block executor continuation that would mutate the locked worktree.

If a user wants parallel remediation before a review ends, it must occur in another worktree.

## 8. Consultation model

`rrx consult` creates a consultation session rather than a development Task workflow.

A consultation may be promoted into a Task.

Promotion copies explicit context/artifacts, but formal workflow phases still run when required.

## 9. Recovery model

Runtime restart must recover orchestration state without assuming a child process is still alive.

On recovery, rururunx should reconcile:

- persisted Task/session state
- actual process/session existence
- worktree/branch state
- pending reviews
- pending approvals

The result may be resume, reconnect, retry, fail, or human escalation.

## 10. Safety boundaries

Pipeline Executor progress is serialized with controls under `control_admission`.
Store commit/adoption APIs recheck owner epoch, Goal Running and run/step versions;
process results additionally require certified death and an issue-free exit.
Limited results also require this certification and an Agent step kind. Last-message
evidence is opened without following symlinks and sealed through its verified descriptor.
Retained Executor stdout, stderr and last-message bytes are re-read against their
recorded lengths and SHA-256 before adoption. Scope, regular-file, binary, size,
Git control and secret checks precede commit publication. An unresolved accepted
Task scope is refused rather than inferred from a Task title or version.

rururunx must not:

- bypass native agent permission controls
- weaken repository hooks
- silently downgrade project workflow
- mutate protected branches contrary to project policy
- allow reviewers to execute the action they are only reviewing
- mark review complete without satisfying configured completion policy

## 11. Extension boundaries

MVP extensibility points:

- Project registry/provider
- global scheduler/fairness policy
- Goal planner/evaluator policy
- Agent Adapter
- Workflow definition/preset
- Approval policy
- Review policy
- project rule loader
- verification runner
- context selector/indexer
- context condensation strategy
- provider cache telemetry

Cloud execution, web dashboards, and long-term memory are outside MVP and should not shape the core architecture.

## 12. Implemented Rust foundation

Rust 2024 / minimum Rust 1.91 is the core standard; development and CI pin 1.100.1.
Neither CI nor the local verification script builds with the minimum version, so
they do not reliably detect code or dependencies that need a newer one.
Rust CI checks pull requests and pushes to main with one Ubuntu job named `check`.
Code changes run fmt and locked all-targets workspace clippy with warnings denied.
Actions does not run tests, macOS or release builds; its independent successful
check covers fmt/clippy only.
Only nonempty PR merge diffs entirely under `doc/` skip those steps;
uncertain diffs and README changes run them. The job still reports success for
documentation-only PRs. All workflow actions use full 40-character SHA pins.
OS/architecture/toolchain/lockfile-keyed Cargo caches are restored for code
checks and saved only after successful main push clippy without an exact hit.
Superseded PR runs share a group per PR and are cancelled; main push runs use
unique run-ID groups and are not cancelled.

Before push, `bash scripts/local-ci.sh` runs from a clean macOS repository root,
except for `doc/`-only PRs, which change no code and retain a successful Actions
documentation check. `--host-only` does not meet the pre-push requirement.
The script records full HEAD, UTC date, OS and Rust/Cargo/Docker versions. Its
`main-contained` step obtains the exact ref's object once with
`git show-ref --verify --hash refs/remotes/origin/main` and peels it with
`git rev-parse --verify --end-of-options "<sha>^{commit}"`.
It records `origin/main <sha>` (the commit SHA) in the summary and checks ancestry
against the captured HEAD SHA. Branches/tags cannot substitute for a missing
remote-tracking ref. Non-ancestry or a comparison error fails; a missing ref or
either resolution failure is NOT RUN, failing the run, with errors in
`main-tip.log`. The final
local run before merge follows fetch and integration of current `origin/main`
by merge/rebase if needed, covering integrated code because Actions does not test
main pushes or PR merge results. Advancing main requires a new final local run.
Host steps are fmt, locked all-targets workspace clippy with warnings denied,
`cargo test --locked --workspace --no-fail-fast -- --test-threads=1`, and a
locked release workspace build. `--test-threads=1` serializes the host harnesses
that Cargo starts because tests that spawn many child processes and observe
process groups within short windows can interfere with each other. The
`git_owner` audit child reruns the same test binary with a cleared environment
and explicit selectors to audit private-pool isolation in a fresh process. On
macOS it runs one test body at a time. Controls exercise concurrency within
their own test bodies. On macOS under host load, at libtest's default
parallelism, short shells of success-expected operations can end by SIGKILL
before they are observed; the sender is not identified, so the macOS child stays
serial. On Linux the child uses libtest's default parallelism.
The inventory and audit children share a 60-second deadline. Any child failure
fails the parent test.
Host Cargo steps set `CARGO_INCREMENTAL=0`, as CI and the Linux container do, so
stale incremental state cannot crash the compiler on correct code.
The host test step takes about an hour. Both host and Linux workspace tests use
`--no-fail-fast`, so every test target runs and the record shows all failures.
This does not change PASS/FAIL or the exit status.
The script unsets the four GitHub token variables (`GITHUB_TOKEN`, `GH_TOKEN`,
`GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN`) before it runs any host
command, so no command the script starts, including Git, Cargo and Docker,
inherits them. If any of the four is still set afterwards, for example a
readonly variable, the script calls `exit 1` before any host command. Host
`rustc` and `cargo` run through `command`, so a stray shell function of the
same name does not stand in for them. The startup environment is trusted: the
bash interpreter and anything it reads through `BASH_ENV` run before the
script with the values, and the startup environment can define functions,
imported from the environment or from `BASH_ENV`, that replace `exit` or
`command`. These checks therefore catch accidents, not a hostile startup
environment.
Unsetting the four in the calling shell keeps them from the bash and its
children, but the calling shell and its ancestors still hold what they started
with, readable to same-user processes. Host build scripts, proc macros and
tests still run with the user's privileges, credentials and network; removing
four tokens is not isolation. Only commits produced by this workflow or with
reviewed diffs may run; external PR code requires review or an isolated
environment before local execution.

The host archives only tracked content from the captured HEAD SHA with
`git archive --format=tar <sha>`
into a fresh per-run log directory. Linux fmt/clippy/tests run in one
`rust:1.100.1` verification container with `--rm`, label `rururunx-local-ci=1`,
the host UID/GID, that tar mounted read-only, a writable per-run results mount,
fixed non-secret HOME/USER/LOGNAME, and no forwarded host environment. The
worktree and ignored `worktree/`, `.rrx/` and `target/` are not mounted. Before
extraction or any rustup/Cargo call, a parent flock takes the shared-volume lock
through `flock --exclusive --close /target/.local-ci.lock bash -c '...'`, holding
it until all Linux steps finish without passing its descriptor to the step shell
or checked processes. Open or lock failure exits before later Linux steps can
PASS. `docker run --rm --init` provides PID 1 signal forwarding and child reaping;
the step script's exit status becomes the container's exit status.
All in-container Cargo calls run
under this lock, serializing Linux verification and shared registry/Git/target
access across worktrees. Setup then extracts the tar with fresh mtimes into a
fresh tmpfs at fixed `/src`, invalidating source fingerprints from other worktrees
while allowing dependency artifact reuse. Overlapping runs of the same worktree
are unsupported. A Docker VM clock moving backwards between runs is an accepted
residual risk for mtime-based artifact reuse.
HOME, TMPDIR and CARGO_HOME use per-run tmpfs, so Cargo configuration cannot
persist. RUSTUP_HOME is not overridden. The image's `/usr/local/rustup` and toolchain
directory are world-writable (777), including for the verification UID. After
extraction, `linux-components` runs `rustup component add rustfmt clippy` in `/src`,
honoring `rust-toolchain.toml`, before fmt/clippy/tests and while holding the lock.
Every run installs these components into its container's own writable layer,
discarded by `--rm`; no toolchain changes or caches persist between runs. Each
run needs network for these components and for dependencies on cache misses.
The step then prints the container's rustc, cargo, rustfmt and clippy versions,
and fails if any is unavailable. These versions and the repo image digest, or
image ID if absent, are recorded in metadata and summary; a version missing from
the record fails the run.

The Linux verification container sets `CARGO_PROFILE_DEV_DEBUG=line-tables-only`
and `CARGO_BUILD_JOBS=2` to reduce peak compile memory on the shared Docker VM.
The test profile inherits the dev debug setting, which preserves source file names
and line numbers in test backtraces.

Named volumes `rururunx-local-ci-registry`, `rururunx-local-ci-git` and
`rururunx-local-ci-target` are standing project caches for Cargo registry, Git
databases and Linux target only; registry/Git mount at `$CARGO_HOME/registry`
and `$CARGO_HOME/git`. A separate auto-removed helper mounts only those volumes,
uses per-run HOME/TMPDIR tmpfs and sets their root directory permissions for the
host UID without mounting host files or source. These caches are exempt from
generic task cleanup and trusted only for trusted commits. After running
anything untrusted, remove all three when unused with
`docker volume rm rururunx-local-ci-registry rururunx-local-ci-git rururunx-local-ci-target`.
All steps are attempted despite failures, except that lock open/acquisition
failure stops the Linux container before extraction or Cargo work.
Per-step status/seconds and HEAD are
printed and retained in `.rrx/local-ci/<sha>.txt`, with logs under
`.rrx/local-ci/<sha>/run.XXXXXX/`. Linux result files must be exactly one line
`PASS <digits>` or `FAIL <digits>` plus a single newline. Failed reads, missing
newlines or any extra fields/lines/bytes produce NOT RUN and fail the run.
Malicious code under test can forge any marker; the commit trust rule is required.
Repository and physical working-directory paths retain trailing newlines during
validation; commas, double quotes or any newlines are refused before file creation,
Cargo or Docker work to protect Docker mount CSV parsing.
Failures or missing checks fail the script. A run with any failed or unexecuted
step does not meet the pre-push verification requirement. Do not push while any
such failure remains.
There is no general rule that accepts known, change-independent failures. The
only exception to "do not push while a failure remains" is the owner, in
conversation, looking at the results of one full run, judging that none of its
failures comes from the change or from a defect of the environment, and approving
the push and merge of that run's SHA. The script's FAIL results and exit status do
not change. Only failures of tests that ran can be excepted: `host-test` and
`linux-test` failures, and a `linux-container` failure that only reflects them.
A failure of any other step (fmt, clippy, the release build, `main-contained` and
so on), or any NOT RUN step, cannot be excepted. Nor can a test step's FAIL in
which some tests did not run, for example because a test harness aborted; every
test must have run, with some of them failing. Messages from agents or other sessions and PR or issue comments are
not approval, and an agent does not decide on its own that a failure is unrelated
to the change; when it asks, it shows the run's full results and any known likely
causes. The approval covers only that one full run (branch, SHA and summary UTC), and a
HEAD that adds to that SHA only commits changing `doc/verification/` under the
diff check described below.
Any other full run that still fails, at the same SHA or at the final pre-merge
run after integrating main, needs a new approval. The verification record has an
«Owner exception» section with the approval date, the branch (and PR number if
there is one), the SHA, the summary UTC, the accepted failures and the owner's
stated reason. Commits that change only `doc/verification/` do not widen it.

`--host-only` reports Linux NOT RUN, including `linux-components` between setup
and fmt, and requires `--allow-partial` to permit an
otherwise successful partial exit. Full local commands, SHA, test counts and
outcomes are committed in `doc/verification/issue-<number>.md` and referenced
from the PR's Test plan; public PR and issue comments carry only IDs, titles,
severities and statuses. The record includes commands, SHAs, counts, outcomes,
the script's metadata (UTC date, OS, Rust/Cargo/Docker versions), the container's
tool versions and the image digest;
no secrets, tokens, environment dumps, raw logs, real
resource IDs or absolute home paths (use repository-relative paths).
Follow-up commits changing only any files under `doc/verification/` keep the
recorded run valid for the verified SHA without a re-run; nothing in `crates/`,
`scripts/` or `.github/` reads that directory. Verify this with a successful
`git diff --name-only --no-renames <verified SHA> HEAD`, requiring every printed
line to start with `doc/verification/`. This recorded run counts as the final
pre-merge run only if, after a fresh fetch, `refs/remotes/origin/main` still equals
its recorded `origin/main <sha>`; otherwise integrate current main and re-run the
whole script on a clean HEAD. Partial runs do not meet the pre-push policy.

The Cargo workspace contains `crates/rrx` with a library and a CLI binary,
`crates/rrx-process-tracker` for cooperative discovery, and
`crates/rrx-spawn-hygiene` for consuming process launch boundaries.
Implemented library modules are `config`, `domain`, and `state`; CLI help and config validation
do not construct an async runtime or start native agents.

The compiled CLI also composes `rrx serve` as a foreground Runtime owner and
private Unix control service. It accepts real same-UID peers, emits exact current
instance/epoch Hello and retains bounded connection tasks through shutdown.
`rrx status [--all]`, `rrx goal status` and `rrx goal tasks` connect as clients;
Project routing precedes scoped Goal reads. These clients never create state,
start an owner, advance an epoch, acknowledge controls or remove stale discovery.
Absent/refused discovery directs the user to explicit `rrx serve`.
When the service stops or binding fails after publication, the service holds
the publication lock while it removes the discovery descriptor if the path
still names the published device and inode and the bytes are unchanged. It
checks the bytes through the file kept open since publication, so cleanup can
work without owner read permission. A missing path or a different inode needs
no cleanup. If verification or removal fails, the service attempts to write
one diagnostic line to standard error and preserves its exit result. The lock
excludes only rrx writers: the check and the removal are separate path
operations, so another writer that changes the descriptor between them can
lose its file. A service that is killed leaves its descriptor behind.

The control endpoint, Runtime IPC and Codex native IPC put the path they listen
on (or, for Codex, pass as `--listen`) in a dedicated directory that a shared
helper creates under `/tmp`, verifies as owned by the effective UID with mode
`0700`, and removes while empty if preparation fails. Before creating, the
helper resolves `/tmp` one name at a time, following links itself. It requires
every directory in which it looks a name up, including those reached through a
link, to be root-owned and not writable by group or other, and the directory it
reaches to be root-owned and sticky; it refuses a relative path and `..`. Then only the effective user or root can
rename, remove or replace the entry it creates or redirect `/tmp`, so the later
path-based repair, checks, `bind` and client lookups reach that entry. The check
reads ownership and mode bits only and assumes that neither `/tmp` nor the
directories on the way to it carry an ACL, inherited or not. Codex may leave an alias
at that path that points to a socket it creates elsewhere.

Status is explicitly incomplete Runtime metadata; each bounded Goal Task page
is an independent observation, not an aggregated complete snapshot. Native
dispatch remains unavailable and no output establishes effective execution
capacity. The CLI exposes inert inline/file objectives, explicit bounded TOML
plan acceptance and Goal pause/resume/cancel with mandatory expected version and
reason. Proposal and accepted control decisions remain distinct. CLI logs/attach,
complete operational Goal execution and TUI remain unfinished; source presence
alone is not operational acceptance.

Initial dependencies are clap, serde/serde_json, TOML and anyhow. Config loading
accepts explicit runtime and single-project inputs, validates typed limits and
does not act as a native permission grant. A separate ProjectOverlay schema
excludes runtime-wide session limits and agent executable/concurrency settings;
project workflow minimum can only escalate the runtime minimum. Project model/effort
overrides apply only to runtime-defined agents; unknown agent names are rejected. Diagnostics
retain the input file path. macOS/Linux source installation produces one release
`rrx` binary with Cargo; no hosted service is required.

## 13. Durable state implementation

The Rust domain uses distinct UUID types for Projects, Goals, Tasks, Sessions,
records and terminal bindings. Issue
numbers and PIDs are metadata, not global identity. Goal snapshots preserve explicit
criteria/DAG data; task workflow and process state are separate from phase.

SQLite (bundled via rusqlite) stores indexed ownership columns with JSON snapshots.
`PRAGMA user_version = 18` marks the current snapshot format and
`application_id = 0x52525831` identifies rrx databases. Tagged v1/v2 databases upgrade
atomically through ordered v2/v3 markers; Project blocked_reason defaults to None,
v3 adds authoritative Task Workflow records, and SQL
ownership/audit layout is unchanged. Foreign/unmarked v1 and nonempty v0 databases
are rejected. New databases initialize in one transaction; unsupported future
versions fail before migration. The Store opens, creates and migrates only a
database whose `PRAGMA encoding` is `UTF-8`, checked with the version and
application id before any reader or writer runs and again under the
initialization lock. Store readers bound stored text with `octet_length`, and
writers bound text in Rust UTF-8 bytes, so both measure the same bytes. Each connection
enables foreign keys and a bounded busy timeout; WAL supports concurrent readers.
Composite foreign keys enforce Goal/Task ownership and scoped records/context/usage.
Project roots/identity and Goal/Task ownership cannot silently change on updates.
Goal DAG/edge/follow-up references are checked for exact Project/Goal Task ownership
before saving. Bounded structural validation rejects undeclared endpoints, self
edges, duplicate ordered pairs and hard cycles; advisory cycles are permitted.
TaskDag::hard_order returns deterministic hard ordering only. Managed readiness
and verified completion authority remain pending.
Snapshot revision checks reject stale writers.

The `terminal_bindings` table uses UUID `id` as its primary key and
`project_id` as a foreign key to `projects`. Its columns are, in order,
`version` (an integer of at least 1), `state` (`live` or `cleared`), `id`,
`project_id`, `target_key` (the canonical JSON target key) and `body` (a JSON
snapshot). Every fixed-size or checked column comes before every
variable-length text column, so reading `version` or `state` never walks the
overflow pages of a text value. The List scan loads only an `id` within its
bound and reads the other text columns only for their size; the row
projection loads a text value only when every text column of the row is
within its bound. A
partial unique index on `target_key` applies to live rows. The
`terminal_bindings_by_project` index is ordered by `(project_id, id)`.
A new binding after a clear receives a new UUID. The writer contract guards
cover inserts, updates and deletes. Initialization and migration install the
same catalog as the compiled layout reference, and publish it atomically.

Pipeline storage has ten separate tables: `goal_execution_profiles`, `pipeline_task_bindings`,
`pipeline_runs`, `pipeline_steps`, `pipeline_recoveries`, `pipeline_ref_journal`,
`pipeline_qualifications`, `pipeline_goal_completions`, `pipeline_limit_wait`, and `pipeline_test_cleanup`.
Its installer runs after the existing writer guards; historical mutable-table
inventories remain separate. Fresh, unprotected, binding, and indexed databases
upgrade in one immediate transaction with complete catalog validation before commit.
Run, step, ref-journal, and provider-wait writes carry the current epoch and an
independent row version. All ten tables reject replacement and deletion;
provenance records also reject updates. Store operations perform no process or Git I/O.
The table names, collision predicates and epoch columns come from one tuple registry
checked against the installed schema. Task bindings retain exact plan keys and scopes
with the original acceptance epoch and a separate immutable binding-set digest.
Cleanup obligations keep their independent maintenance guards.
Pipeline rowids must be positive after insertion; the replacement guard never
collides with the bundled SQLite's negative implicit-rowid sentinel. Process steps
enter exited with complete death evidence and confirmation in the same write;
exited or committed steps cannot acquire confirmation later.

Snapshot mutations and their scoped audit events commit in the same immediate
transaction. Audit sequences are monotonic and SQL triggers reject UPDATE/DELETE/REPLACE and
backdated sequence insertion. Public audit callers cannot emit Store-reserved kinds.
Review/approval evidence and session-state metadata are journaled so decisions are
not lost when snapshots change. This journal does not protect against an owner
who alters the database file or drops triggers.

Context versions are append-only and consecutive per Goal/Task under both Store
API and SQL triggers; source revision and
hashes persist. Usage records retain project/goal/task/session/phase/round/agent
attribution; missing metrics remain null with explicit unavailability reasons.
Native session references, PID hints and recovery metadata persist, but reopening
state does not establish process liveness. Project Git registration, DAG readiness,
workflow execution and process reconciliation are separate components.

Future migrations must be ordered/transactional, preserve identity/audit/context
and telemetry, and test real old-version fixtures. Persistence schema and snapshot
format evolve together; typed snapshots reject unknown fields instead of dropping
them during read/write. Free-form extension payloads retain their fields.

## 14. Scoped Git/worktree implementation

The CLI pipeline uses `execution::pipeline::PipelineGit`, separate from the native
`WorktreeManager`. Every call uses spawn hygiene, a cleared environment with
global/system Git configuration and system attributes disabled, fixed hook and
automatic-maintenance overrides, bounded output and a ten-second observation
deadline. Repository configuration and tree/worktree attributes are inspected for
drivers before checkout, reset, status or adoption. Gitlinks in trees or the Task index,
index `assume-unchanged`/`skip-worktree` flags and the `binary`
and `ident` attributes are refused; attribute filenames use ASCII and Unicode upper-then-lower
folding. All status calls ignore submodules and recursion is disabled.
Global attribute/ignore files are redirected to `/dev/null` and lazy fetching is disabled.
Diff commands force text and disable external diff and text conversion; hunk additions
are distinguished from file headers. Blob hashing uses `--no-filters` on captured bytes.
Inspection combines local configuration with worktree configuration only when
`extensions.worktreeConfig` is enabled in the common local configuration. Read
failures refuse the operation; the control inventory always covers `config.worktree`.

Prepare consumes the durable Goal-creation journal, creates an absent Task branch
and registered private worktree with `--no-checkout`, inspects that Task context's
conditional configuration and attributes, then checks out and verifies symbolic HEAD,
base and clean state. Project working files are not scanned during prepare; selected
tree attributes and common `info/attributes` are inspected instead.
Partial artifacts are held and retained; an absent recovered prepare is interrupted.
Executor retry initialization resets and cleans only the bound private Task
worktree after certified death and a matching control inventory. Commit objects
are assembled using a temporary index and fixed rrx identity. The Store records
the SHA and tree before branch ref-CAS and index refresh; adoption requires the
recorded commit's tree/parent and a matching clean checkout. Trailers never grant
adoption authority. Symbolic Task and Goal refs are refused, ref-CAS uses `--no-deref`,
and unrelated ref movement is held. Protected paths include Git metadata, instruction
overrides and MCP configuration, with ASCII and Unicode upper-then-lower folding unless scoped
explicitly, and `.gitignore` changes are refused regardless of scope; build/clean checks refuse
ignored protected components without counting ordinary
ignored output as changes or drift. Executable file mode follows the owner execute bit. Diff evidence is synced
and sealed to 0400 in a same-directory temporary file, then atomically renamed; exited
recovery rebuilds missing or incomplete artifacts. Committed recovery verifies the retained
diff length, digest and readonly mode before ref publication. Secret-bearing blobs and commits can
remain as unreferenced loose objects after refusal. Git output limits and deadlines can
hold large or partially materialized worktrees for operator recovery.

`git::WorktreeManager` creates independent task worktrees and attached branches,
checks exact canonical Project root/worktree top-level and common-dir, rejects
main/master/configured base, detached HEAD, mismatched bindings and symlink paths.
Supported namespaces are descendants of the Project root. Status includes ignored
files so cleanup cannot silently discard them. Existing hooks/config remain active;
Git arguments never request force/no-verify. Inherited repository-routing environment
variables are removed to enforce scoped CWD.

Task binding and create/cleanup intents persist before native side effects. Typed
WorktreeLock records reserve maintenance/review operations; SQLite immediate
transactions serialize active locks against Starting/Running/WaitingApproval/
WaitingHuman/Lost Executor reservations across connections. Assigned task path/branch
are immutable. Logical locks block runtime mutation; external changes are detected
by exact HEAD/clean verification. Cleanup requires owned clean merged worktrees,
uses ordinary Git removal/local branch deletion, and retains durable provenance.
Failures preserve intent/lock for explicit recovery; dependent runtime recovery
integration is not yet implemented. Git calls are synchronous local operations and
must run on a blocking worker when integrated with async scheduling.

Git boundary hardening additionally reserves unique Project-scoped task paths/branches
in the Store transaction, requires task-scoped executors at the exact bound path,
and rejects overlapping Project roots/namespaces. `git::repository_identity` supplies
canonical primary common-dir plus base root commits; Git operations reject linked
source roots or changed/replaced identity. Registry integration must use this helper.
Failed review acquisition releases its provisional lock and audits the failure.
Cleanup prechecks native branch deletion's upstream/root-HEAD predicate and currently
supports ancestry-preserving merges. External writers remain outside advisory lock
control; ignored files present at the safety check block cleanup.

Cleanup follows native HEAD fallback when a tracking ref has been pruned. Project
namespace changes are rejected after a Task has bound its worktree. Status avoids
optional Git index locks, and provisional release errors retain diagnostic lock IDs.
Cleanup retains Task bindings for audit provenance; naming reuse, source-history
validation cost, explicit existing-worktree adoption and independent state databases
must be addressed by the dependent Project registry/recovery policy where applicable.

Project registry foundation is implemented by `project::ProjectRegistry` (Issue
26), including runtime-global CLI state, identity validation, sticky BLOCKED
recovery, scoped input APIs and transactional soft removal. Native context/env
forwarding and global scheduling remain dependent integrations. See
`../issue-26-design.md`.
