# Issue 123 verification

Real-machine acceptance of the local development cockpit (§18.3, §18.4 of
`doc/design/issue-117-cockpit-design.md`). A condition not run is reported as
**not proven**, never as passed.

## tmux qualification at the integration commit

The proven-version entry needs records taken with the limits digest of the
build that carries it (B4). #120 and #122 added constants to the digest, so the
earlier #118 and #120 runs no longer count and both tmux entries were run again
at `195b2e99eeab739e69a11eee79e443bebd0bf342`.

Common fields: macOS `Darwin 27.2.0`, `tmux 3.8`, tmux binary SHA-256
`dfbb8c547d6df2aafdf3d106bff3480b7e9a751753f9e77da0257897c629998b`.

### `scripts/test-outside.sh cockpit-tmux-qualify`

UTC 2026-12-02T02:56:48Z, harness SHA-256
`2596a422ba163110540eb054a77523717c678db966e175270988da39b364eae8`.

| Condition | Result |
| --- | --- |
| B1 | Valid run: all 205 positive controls wrote their markers; product-argv marker counts recorded (aliases fire, the accepted Q7 residual) |
| P-T1 | pass |
| P-T5 (7 cohorts × 10,000 deliveries) | pass in every cohort; `wrong_proofs` 0 and `invalid_bytes` 0 everywhere |
| B2-view | pass |
| P-T6 (10,000 panes created and killed) | pass |
| P-T13 (template, pane and client loss, 1,000 runs each) | pass; the handed-then-lost revocation part did not run there (it runs in `cockpit-tmux-adapter`, design §18.3.1) |
| P-T2 | **not proven**: tmux 3.8 cannot produce the effective-only state `0:1`; the window, pane, both and `pane_synchronized` configurations are refused and the sync-off control reaches only the target. The owner accepted this residual on 2026-11-29 |
| B2 | fail only because it includes P-T2 |

### `scripts/test-outside.sh cockpit-tmux-adapter`

UTC 2026-12-02T03:37:26Z, harness SHA-256
`3b24e311e0488047471fd464e7d1a869690e211ff2f74abf7e979d8b3d5c8b55`.

| Condition | Result |
| --- | --- |
| P-T4 | pass |
| P-T7 (bytes 0x00–0xFF) | pass, 256 of 256 bytes; P-T7 restricted set pass |
| P-T9 | pass |
| P-T14 | pass (decimal value that advances) |
| P-T8 adapter part | pass |
| P-T8 Ghostty visual comparison | **not run**: needs the operator's Ghostty session (sent to the operator with the B3 run) |

### Not yet proven for the proven-version entries

- P-T8 Ghostty comparison and B3, P-G1–P-G7: the operator run at
  `195b2e99` (procedure in `doc/verification/issue-118.md` and
  `doc/verification/issue-120.md`).
- The product-path acceptance (§18.4 steps 1–14, P-T10–P-T12, P-C1–P-C2):
  after the entries exist.

These were the open items at the time of that run. Ghostty 1.4.0 is now in
`GHOSTTY_PROVEN_VERSIONS` (B3 and P-G1 to P-G7, `issue-118.md`), and tmux 3.8
is in `TMUX_PROVEN_VERSIONS` with its `E-tmux-3-8` record in `issue-120.md`;
the product-path acceptance below is what remains.

## `cockpit-accept`

Run on the host from a terminal with the pinned Rust toolchain, cached Cargo
dependencies, the fixed tmux executable and an absolute `TMPDIR`. Use the
printed product commands from a second terminal. For the full checklist, use
a dedicated headed Chrome process/profile and a Ghostty client for the
fixture. Keep both on synthetic data.

```sh
/bin/bash scripts/test-outside.sh cockpit-accept
```

The entry builds the locked, offline release `rrx` and uses it for rrxd and
`rrx cockpit serve`. It prints the canonical URL, the fixture-specific CLI and
tmux commands, and the log path under `.rrx/test-outside/cockpit-accept/`. The
fixture has one named tmux server with two raw recorders, one in each registered
Project (`fixture-A`, `fixture-B`). Type `quit` or press Ctrl-C to finish. The
fixture also stops after 30 minutes. Recorder files are removed during cleanup,
so capture the required evidence while the fixture is live.

The `RRX_QUALIFY` records identify the source commit, harness hash, tool
versions and binary hashes, OS and UTC. B4 scans the release binary for the
existing test-only tmux pin marker `rrx-tmux-adapter-test-only-pin-issue-120`.
On startup and after cockpit restart, a synthetic read-only session verifies
that the fixture socket is `not_admitted`. Live sockets listed alongside it
are also `not_admitted`. Stale socket paths can be `unconnectable`.

- `observe` runs the automated part of P-T10 after operator admission and
  attachment. It verifies that the product overview and its foreground and
  hidden view refresh while `destroy-unattached` is enabled. It compares
  `session_attached`, client lists and window dimensions to the baseline and
  verifies that the fixture session survives.
- `check-bytes` runs the recorder part of P-T11. A must contain precisely
  `RRX123-A`, with no newline, and B must be empty. Run it immediately after
  step 4 and before typing any further markers.
- `status` reports fixture pane IDs, PIDs and sizes, plus each recorder's
  byte count and SHA-256 for before/after comparisons around P-T12 and the
  refusal steps. `respawn-a`, `restart-server` and `restart-cockpit` act on
  the processes owned by the fixture. `restart-cockpit` kills the cockpit and
  starts it on the same port for the reconnect check.

The fixture prints `"tmux":"qualified"` or `"unproven"` in its
`product-path-versions` record, by the same exact match the product uses
(client, server and limits digest against `TMUX_PROVEN_VERSIONS`):

- Qualified pair (tmux 3.8 client and server at the pinned digest): run the
  printed fixture `Admit` command and continue with the checklist.
- Unproven client: the fixture runs the product CLI itself, requires the
  `client_unsupported` refusal, and leaves the admission-dependent checks
  **not proven**. A fixture `PASS` can include these `not_proven` records.
- Proven client with an unproven server: the fixture server runs the client's
  own binary, so this is not expected. The fixture records `not_proven` and
  stops with an error instead of a `PASS`.

Ghostty 1.4.0 has passed B3 and the P-T8 visual comparison (`issue-118.md`,
`issue-120.md`).

### Operator checklist

Record a screenshot at each headed Chrome step. Use synthetic markers and
the printed fixture commands. Redact launch codes and session tokens from
screenshots, Network captures and notes.

1. Before admission, record the fixture and any other live sockets listed by
   name as `not_admitted`. Run the printed `admit` command for the fixture,
   record the warning, confirm with `y` and record the generation. This step
   is for a qualified pair only; with an unproven client the fixture has
   already recorded the `client_unsupported` refusal, and the admission steps
   stay **not proven**.
2. Run the printed `open` command. Record both Projects, worktrees, panes,
   source labels, and the matching CLI and page-header session label. Record
   the static 421 page at `localhost` on the same port.
3. View pane A. Record updating frames and disabled input. Try typing and
   verify both recorders remain empty.
4. Run `open --allow-input`, grant A and type `RRX123-A` once without pressing
   Enter. Record the marker in A and in the Ghostty fixture tmux client. Run
   `check-bytes` and record its result and the two Project groups.
5. Note both recorder lengths and keep DevTools open on the WebSocket to
   record the sent input frames (bytes per `(connection_id, delivery_id)`) and
   their results. Revoke while input is in flight. Right after the click,
   before the `revoked` result appears, click the pane's input area and type
   a marker; record that the input area was already disabled. If that window
   could not be observed, record the step as not proven. Then record the
   completion's `accepted_by_tmux` (arrived) and `unknown` (may still arrive)
   outcomes and the view clearing with no frame after `revoked`, confirm in
   DevTools that no `input` frame was sent for the marker, and compare the
   bytes appended since the noted length with the frames and results:
   exactly the `accepted_by_tmux` deliveries and each `unknown` delivery at
   most once, and nothing else (the marker produced no bytes). Without the
   frames or results, record the step as not proven.
6. Regrant on the same tab. In DevTools, send a synthetic frame carrying the
   old grant ID. Record refusal and bytes delivered using the new grant.
7. Grant A and B in two tabs, then run `revoke --all` while typing in both.
   Note the recorder lengths and record the sent frames and results first.
   Record in-flight outcomes by connection. Each pane's appended bytes are
   exactly its `accepted_by_tmux` deliveries and each of its `unknown`
   deliveries at most once, and nothing else. After the CLI reports
   completion, type a confirmation marker in each tab and confirm in DevTools
   that no `input` frame was sent for it and that it produced no bytes.
   Without the frames or results, record the step as not proven.
8. Turn `synchronize-panes` on from the Ghostty fixture client. Record
   `target_stale` on the next input and confirm B's recorder did not grow.
   Turn synchronization off on the fixture.
9. Run `respawn-a` while A is viewed. Record `target_stale`, the cleared
   view, changed PID, and absence of bytes or frames from the new process
   under the old view.
10. Run `restart-server`. Record `not_admitted (expired)` at the same name
    and verify that nothing is sent before a fresh admission.
11. From a synthetic page served on another `127.0.0.1` port, try `fetch`
    and WebSocket to the cockpit. Record both refusals, the Origin and the
    relevant Console and Network entries (P-C2).
12. Close the tab and reopen with a new launch code. Record the uninterrupted
    Ghostty tmux client and absence of a grant.
13. Record Ghostty's prompt on Discover, the typed deny message, the list
    after allow, exact Focus and absence of input controls. With Ghostty
    quit, verify Discover and Focus launch no process. Change the working
    directory in a synthetic terminal and record its classification after
    the next Discover.
14. Confirm a synthetic candidate using the printed `bind` command. Record
    `operator_confirmed` and verify the browser has no bind or admit control.

- **P-T10** Attach the Ghostty client to `accept` and run `observe` after
  admission and after pane A appears in the overview. Keep the client
  attached at the same size during both view phases. Record the automated
  result, client responsiveness and unchanged dimensions.
- **P-T11** Record A's exact marker, B's empty recorder and grouping under
  `fixture-A` and `fixture-B` in step 4.
- **P-T12** Capture `status` before and after closing the tab, killing the
  fixture Chrome process, and running `restart-cockpit`. Record unchanged pane
  PIDs and recorder hashes, the need for a new grant after reconnect, and the
  need for fresh admission after cockpit restart.
- **P-C1** In DevTools, record Chrome's Origin on same-origin POST and WS.
  Confirm the fragment is absent from HTTP requests and server logs, and
  sessionStorage is isolated on a different loopback port. Record one
  successful exchange for a synthetic launch code opened via the CLI's
  `/usr/bin/open`, then refusal when the same code is used again.
- **P-C2** Record the second-origin results from step 11.

### Smoke run without an operator (host, commit `c699af91` plus the uncommitted `cockpit-accept` diff)

The entry built the release binary and started the fixture; with no operator it ran until the 30-minute limit (an empty stdin does not end it) and cleaned up: the temporary directory and the fixture tmux server and socket were gone afterwards.

| Record | Result |
| --- | --- |
| B4 release override (marker `rrx-tmux-adapter-test-only-pin-issue-120` absent from the release binary) | pass |
| `fixture-not-admitted` | pass |
| `unproven-tmux-refusal` (`client_unsupported`) | pass |
| `product-path-versions` | tmux 3.8 `unproven`, 0 Ghostty pins; limits SHA-256 `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`, restricted `d7d5fd6e6ed717c84ba716fefbfb9dd7cc2634351360fdf01ed9678b5f77e17e` |
| P-T10 automated part, P-T11 recorder bytes | not proven (no operator, no admission) |

Host checks with the diff: `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo build --locked -p rrx --bins` pass; `cargo test --locked -p rrx --lib cockpit:: -- --test-threads=4` 228 passed, 0 failed, 8 ignored.

### Operator runs at `e925bc10`

Common fields: commit `e925bc10fd4b4956921ea4ebc88925ea904a350d` (clean tree),
harness SHA-256 `b71f9e3f8d5253267dfb88b7fa72b0b79cfb206ddbc2a1b2f7c26ee1753df400`,
release `rrx` SHA-256 `98a848b56780d4251dc996864b0b133ef39ab0b828ccf9dcf2e13beb3a2c148f`,
tmux 3.8 (SHA-256 `dfbb8c54…998b`), macOS `Darwin 27.2.0`. Every run:
B4 release override pass, `fixture-not-admitted` pass,
`product-path-versions` tmux `qualified` (client `tmux 3.8`, server `3.8`),
1 Ghostty pin, limits SHA-256 `4b4c3de0…7d23`, restricted `d7d5fd6e…7e17e`.
The fixture ends at its 30-minute limit; afterwards the temporary directory
and the fixture tmux socket were gone.

Run 1 (UTC 2026-12-11T05:25:23Z): no operator step was taken before the limit;
P-T10 and P-T11 recorded `not_proven`.

Run 2 (UTC 2026-12-11T07:07:25Z). The Chrome steps used the operator's headed
Chrome; screenshots are kept outside the repository with launch codes
excluded.

| Step or condition | Result |
| --- | --- |
| 1 Admission | pass: the warning names the unguarded first query, hooks and aliases, and same-UID socket replacement; confirmed with `y`; generation returned (server PID, start time, version `3.8`) |
| 2 Overview | pass: `fixture-A` and `fixture-B` REGISTERED with their roots; one card per worktree (`a`, `b`) with source labels (`tmux_socket_inventory`, `tmux_list_panes`, `git_common_dir_and_base_roots`, `git_worktree_root`, `git_head_file`); page header session label equals the label `open` printed; `http://localhost:<port>/` shows the static `Misdirected request` (421) |
| 3 View only | pass: pane A view shows `fixture-A` with advancing frames; "Allow input to this pane" disabled; keys typed on the view showed nothing; `status`: recorders A and B 0 bytes |
| 4 Grant and input | pass: `open --allow-input`; the grant dialog lists target, server, session, window, cwd, Project and worktree; `RRX123-A` typed once without Enter appears in pane A, `delivery 1: arrived` |
| P-T10 automated | pass (`view_interval_ms` 300, `hidden_view_interval_ms` 2000, `observe_interval_ms` 5000), Ghostty client attached |
| P-T11 | pass: A 8 bytes `RRX123-A`, B 0 bytes |
| 8 Synchronized panes | pass with a different route: `synchronize-panes` was set on the fixture window with the tmux CLI, not from the Ghostty client. Next input refused `target_stale`, the grant ended ("Input disabled: no grant"), A and B recorder sizes unchanged; synchronization turned off afterwards |
| P-C1 reuse | pass: the same launch URL opened in a second tab after the first exchange shows "The launch code was refused (unauthorized)", session none, fragment removed from the address bar |
| 5, 6, 7, 9 to 14, P-T12, P-C1 DevTools part, P-C2 | **not proven** in this run (the run reached its limit; step 11 and P-C2 passed in run 3) |

Before step 8, keys typed in the Ghostty client (the tmux prefix did not
take) went into the panes and split one; those bytes are operator input in
the fixture, not product input, and the step 8 comparison uses the sizes
after them.

Run 3 (commit `211700a4`, which changes only this record; UTC
2026-12-11T07:53:37Z). No operator step was taken before the limit. Step 11
(P-C2) needs no admission and was run against this cockpit from a synthetic
page served on another loopback port (`http://127.0.0.1:<other port>`):

| Step or condition | Result |
| --- | --- |
| 11 / P-C2 | pass: Origin `http://127.0.0.1:<other port>`. JSON `POST /api/session`: the preflight `OPTIONS` got 405 with no `Access-Control-Allow-Origin`, Chrome blocked the request (`PreflightMissingAllowOriginHeader`) and the page saw `TypeError: Failed to fetch`. A `no-cors` `text/plain` POST was blocked by the response (`ERR_BLOCKED_BY_RESPONSE.NotSameOrigin`, `corp-not-same-origin`). WebSocket to `/ws/pane`: error, close code 1006. Console and Network entries were read in the tab |

Run 4 (commit `719d29c7`, UTC 2026-12-11T09:38:21Z) reached its limit before
admission; nothing was proven.

Run 5 (commit `719d29c7`, which changes only this record; UTC
2026-12-11T19:17:49Z; same harness, release rrx and tmux hashes as above).
Admission gave a fresh generation (tmux 3.8). Session label `726b08`. Sent
and received WebSocket frames were captured in the tab by wrapping
`WebSocket.prototype.send` (frame types, connection, grant and delivery IDs,
outcomes and byte counts; no launch code or session token). The Ghostty
fixture client was not attached and Ghostty was not running.

| Step or condition | Result |
| --- | --- |
| 1 | pass: admission warning, `y`, new generation recorded |
| 5 | **partial**: grant A, 40 typed bytes sent as deliveries 1 (1 byte) and 2 (39 bytes), both `accepted_by_tmux`, then Revoke. No delivery was in flight at revocation ("No delivery was in flight at revocation."), so the in-flight `unknown` case is **not proven**. After the click the input area was disabled and the marker typed into it sent no `input` frame; `revoked` arrived and the view cleared. `status`: a = 40 bytes, exactly the accepted deliveries |
| 6 | pass: regranted on the same tab (pane B, new grant ID). A synthetic `input` frame carrying the old grant ID was refused with `grant_required` (the page then dropped its own grant; a second grant was taken). One byte typed with the new grant was `accepted_by_tmux`; `status`: b = 1 byte |
| 7 | **not proven** (not run: a second tab could not be added in time) |
| 9 | pass: with A viewed, `respawn-a` gave `revoked (target_stale)` and the view cleared; A's PID changed 38307 → 85203; a stayed 40 bytes with the same SHA-256 |
| P-T12 | **partial**: tab closed, `restart-cockpit`; `status` before and after shows unchanged pane PIDs (85203, 38310) and recorder hashes; the restarted cockpit reported `fixture-not-admitted`, so fresh admission is needed. Killing the fixture Chrome process is **not proven** (only the operator's main Chrome was available) |
| 12 | partial: reopened with a new launch code (session `6438f3`); no grant and no open pane. The uninterrupted Ghostty tmux client is **not proven** (no client attached) |
| 10 | **partial**: after `restart-server` the server shows `not_admitted` and no pane is listed. The `(expired)` reason is **not proven**: `restart-cockpit` ran first, so the cockpit held no admission to expire |
| 13 | **partial**: with Ghostty not running, Discover showed "0 Ghostty terminals" and Ghostty did not start. The consent prompt, deny message, list after allow, exact Focus and the working-directory reclassification are **not proven** |
| 14, P-C1 DevTools part | **not proven** (not run). In the first tab `location.hash` was empty and `sessionStorage` held one key |

The fixture's exit was `test result: ok`; its tmux socket and temporary
directory were confirmed removed.

Run 6 (commit `58c4d5a3`, which changes only this record; UTC
2026-12-12T00:27:58Z; same harness, release rrx and tmux hashes as above).
Ghostty was running with the fixture tmux client attached in it. Frames
were captured the same way as in run 5. Session labels `06073c` (input
eligible), `57a081` (second tab, input eligible) and `fefa5e` (view only).

| Step or condition | Result |
| --- | --- |
| 1 | pass: admission with `y`, new generation |
| 13 | **partial**: Discover showed "1 Ghostty terminals" and listed the fixture tmux client (cwd from `ghostty_discover`, candidate code shown); the card has only a Focus button and no input control. Focus reported "Focused." and the operator confirmed that the Ghostty window holding the fixture client came to the front. No consent prompt appeared because Automation had already been allowed for this terminal app, so the prompt, the deny message, the Ghostty-quit case and the working-directory reclassification are **not proven** |
| 14 | pass: `bind <candidate> --project fixture-A` first returned `candidate_unavailable` because the candidate code had rotated with the next read; with the current code it succeeded. The worktree `a` card shows `operator_confirmed`, binding version 1. The page has no bind or admit control (buttons: End session, Read first, View, Discover, Focus, Allow input, Revoke and end view, Close view, Cancel) |
| 5 | **partial**: grant A; a 4,000-byte paste was sent as deliveries 1 to 4 (1,024, 1,024, 1,024 and 928 bytes), all `accepted_by_tmux` before the Revoke click about 0.1 s later. "No delivery was in flight at revocation", so the in-flight `unknown` case is again **not proven**. The marker typed after the click sent no `input` frame (the input area was disabled); `revoked` arrived and the view cleared. `status`: a = 4,000 bytes (exactly the accepted deliveries), b = 0 |
| 7 | **partial**: A granted in the first tab and B in the second; `revoke --all` (run from a script 4 s after start) exited 0 and both tabs received `revoked` with their input areas disabled. The keys sent to the two tabs did not reach the input areas, so no `input` frame was sent and the in-flight outcomes are **not proven** |
| 12 | pass: after the second tab was closed, `open` without `--allow-input` gave session `fefa5e`, "view only", no grant, grant button and input area disabled. The operator confirmed that the Ghostty tmux client stayed attached and working throughout |
| P-T12 | **partial**: `status` before and after closing the tab: pane PIDs 59856 and 59859 and recorder hashes unchanged. Before and after `restart-cockpit`: PIDs 61024 and 61034 and recorder hashes unchanged; `fixture-not-admitted` pass; the open tab showed "The session ended or was revoked (unauthorized)" and needs a new launch code. Killing the fixture Chrome process is **not proven** |
| 10 | pass: after `restart-server` (with the cockpit still running) the same server name shows `not_admitted` · `expired` and no pane; the step 14 binding shows `stale` and `target_not_observed` |
| P-C1 | **partial**: in both new tabs `location.hash` was empty after the exchange and `sessionStorage` held one key. The Origin of the same-origin POST and WebSocket in DevTools and the second-use refusal in this run are **not proven** (the refusal passed in run 2) |
| P-T10 | **not proven** (`observe` was not run) |

The `restart-server` step detached the Ghostty client as expected (pane
size returned from 60x27 to 80x12). The fixture reached its 30-minute
limit and exited with `test result: ok` (P-T10 and P-T11 recorded
`not_proven` by the harness); its temporary directory was confirmed
removed.

### Acceptance result across runs 2 to 6

The operator decided to close the acceptance after run 6 without a
seventh run. Each item below takes its best result from runs 2 to 6. Items
marked **not proven** were not observed and are not counted as passed.

| Step or condition | Result | Run |
| --- | --- | --- |
| 1 Admission | pass | 2, 5, 6 |
| 2 Overview, 421 at `localhost` | pass | 2 |
| 3 View only | pass | 2 |
| 4 Grant and input | pass | 2 |
| 5 Revoke while typing | pass for revoke, disabled input, no frame for the marker and appended bytes equal to the `accepted_by_tmux` deliveries; the in-flight `unknown` outcome is **not proven** (no delivery was in flight at revocation in any run) | 5, 6 |
| 6 Regrant and old grant ID | pass | 5 |
| 7 `revoke --all` across two tabs | pass for both tabs receiving `revoked` with input disabled; input frames during the revocation and their in-flight outcomes are **not proven** | 6 |
| 8 Synchronized panes | pass, with synchronization set by the tmux CLI; setting it from the Ghostty client is **not proven** | 2 |
| 9 `respawn-a` | pass | 5 |
| 10 `restart-server` | pass | 6 |
| 11 / P-C2 Second origin | pass | 3 |
| 12 Reopen with a new launch code | pass | 6 |
| 13 Ghostty | pass for the list, exact Focus, no input control (run 6) and Discover launching nothing while Ghostty is not running (run 5); the consent prompt, the deny message, Focus while Ghostty is quit and the working-directory reclassification are **not proven** | 5, 6 |
| 14 `bind` | pass | 6 |
| P-T10 | pass | 2 |
| P-T11 | pass | 2 |
| P-T12 | pass for unchanged pane PIDs and recorder hashes across closing the tab and `restart-cockpit`, and for the need for a new launch code and fresh admission; killing the fixture Chrome process is **not proven** | 5, 6 |
| P-C1 | pass for the fragment removed from the address bar, one `sessionStorage` key and refusal of a reused launch code; the Origin of the same-origin POST and WebSocket in DevTools, the fragment's absence from HTTP requests and server logs, and `sessionStorage` isolation on another loopback port are **not proven** | 2, 5, 6 |

Observations for follow-up (no acceptance result depends on them):
`last_activity` shows the raw epoch value next to its source; the terminal
cards show the Project ID rather than the Project name.
