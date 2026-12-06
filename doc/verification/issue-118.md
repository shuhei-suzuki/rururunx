# Issue 118 verification record

Conditions follow [the frozen cockpit design](../design/issue-117-cockpit-design.md#183-real-machine-conditions-status-of-every-item-not-run) and [R5-M3](issue-117.md#items-carried-into-implementation). Fill in the empty result cells from a host run. A blank cell denotes an unproven condition. A dirty-tree or short-count run is diagnostic evidence.

## Runs

Run the entry in the foreground with Bash 3.2 or later, an absolute `TMPDIR` and cached dependencies for the pinned Rust toolchain. Replace `<worktree>` with the absolute path.

- `/bin/bash <worktree>/scripts/test-outside.sh cockpit-tmux-qualify`. Uses the fixed Homebrew tmux path on macOS (`/opt/homebrew/bin/tmux` on arm64 and `/usr/local/bin/tmux` on Intel). Uses `/usr/bin/tmux` on Linux. The recorder runs in a private server with `-S <temp>/s -f /dev/null`. The full default is 10,000 deliveries per P-T5 cohort. To run a short diagnostic build change `STRESS_DELIVERIES_PER_COHORT` and record the count and harness hash from that build.
- `/bin/bash <worktree>/scripts/test-outside.sh cockpit-ghostty-qualify`. Requires a dedicated macOS GUI session, a controlling terminal, Ghostty with two separate visible synthetic windows named `rrx-118-a` and `rrx-118-b`, Apple Swift compiler tools, Accessibility permission for the observer, Screen Recording permission for window capture, and the operator's Automation consent action. Start with consent unset so Discover can prompt, then deny and explicitly enable it. Follow the fixture prompts for the two directory changes, relaunch and the second bundle copy. The same-PID cases use bounded cycling of owned children. A missing fixture, permission, PID reuse, or independent observation fails B3. Run from a terminal separate from the two Ghostty fixture windows.
  - Fixture windows: open each with `/bin/zsh -f -c "printf '\033]2;rrx-118-a\007'; exec /bin/zsh -f"` (`rrx-118-b` for the second), then run `precmd() { printf '\033]7;file://%s%s\007' "$HOST" "$PWD"; }` and `cd /tmp` in it. Ghostty learns a terminal's working directory only from OSC 7, and `zsh -f` sends none, so without `precmd` P-G7 sees no directory change. Starting in `/tmp` keeps real project paths out of the list replies.
  - Check the fixture windows with the command below before resetting consent: that command is itself an Apple Event from the terminal to Ghostty, and allowing its prompt grants the consent that P-G3 needs unset. Then run `tccutil reset AppleEvents <bundle id of the terminal app that runs the entry>` (`com.apple.Terminal` for Terminal.app; run the check and the entry from that same app) and start the entry without running the check again.
  - Ghostty restores its saved windows after a relaunch, and a restored window keeps its terminal id (P-G4 records the count). At the P-G5 relaunch the restored windows can be reused as the two fixture windows. At the P-G6 Ghostty-reuse prompt, close every restored window and create two fresh ones, because that case needs terminals whose ids differ from the old ones.
  - Before answering `ready` at each P-G7 prompt, check that Ghostty reports the requested directory for `rrx-118-a` with `osascript -l JavaScript -e 'Application("Ghostty").terminals().map(t => t.name() + " " + t.workingDirectory()).join("\n")'`, run from a terminal outside the fixture.
  - At the P-G5 relaunch prompt, quit Ghostty with Cmd+Q and confirm that no Ghostty process remains (run `pgrep -alx ghostty; echo $?` from Terminal.app: `-a` includes ancestor processes, which macOS `pgrep` skips by default. Only a lone `1` means no Ghostty process remains. `0` lists a Ghostty that is still running, and any other status means the check itself failed; in both cases do not relaunch yet. The Dock indicator can be hidden) before relaunching with `open -a Ghostty`. Recreate both windows as above and answer `ready` only when the check command lists exactly `rrx-118-a /tmp` and `rrx-118-b /tmp`.
  - The entry runs the Ghostty group's cargo command under `/usr/bin/caffeinate -d -i`, after the entry has unset the four GitHub token variables (it does so before running any command; shell functions or `BASH_ENV` exported by the caller run earlier and are trusted like the rest of the caller's environment), because screenshots fail once the display sleeps and the unattended P-G6 loops outlast the idle timeout. Keeping awake is only attempted: if `caffeinate` cannot take its assertion it prints to the log and the run continues. Running `caffeinate -d` in another terminal as well is harmless. With the display kept on, the screen does not lock for the whole run, including while a harness prompt waits for the operator, so stay with the machine or run where no one else can reach it. This is a residual of the dedicated GUI session: narrowing the assertion to the P-G6 loops would need the harness to start `caffeinate -w` itself.
- `/bin/bash <worktree>/scripts/test-outside.sh cockpit-ghostty-qualify-granted`. The same run without P-G3, for a retry after a full run passed P-G3. Automation consent must already be granted. The log records P-G3 as `not_run` (`resumed_after_consent`). Take P-G3 only from a full run with the same `harness_sha256`, tool version and tool SHA-256, and record both log paths.
- `/bin/bash <worktree>/scripts/test-outside.sh rrxd-endpoint`. Runs the #119 endpoint selection after its endpoint tests are integrated. Requires local Unix sockets.

The entry prints each log path under `.rrx/test-outside/<name>/`. Copy the `RRX_QUALIFY` fields and counts into this record. The Ghostty observer records workspace launch and activation events. It also records Accessibility focus events (focused window, main window, focused element) from before the script child starts until the observer replies to the close mark. The harness names every Ghostty generation that libproc shows. Before each script starts, the observer must confirm a watch on each of them and on the frontmost application, which must not be the observer itself. Otherwise the case is unobservable and B3 stops (R5-M3). After the script child exits, the harness sends a fresh close mark. The observer asks every watched application for its focus state and compares it with the state at the opening. It then collects notifications until five consecutive 20 ms steps bring none, or for 2 s at most, and replies. The reply always echoes the mark, with the counts, the state comparison, whether every watch stayed on (`intact`), whether every application answered (`responsive`) and the frontmost application. The harness stops B3 as unobservable on another mark, a lost watch, a missing answer, or a frontmost application that is the observer or unwatched. Notifications and a changed focus state are evidence that something moved, and fail a negative case. Their absence is no evidence that nothing moved, because macOS does not order an application's notifications against its replies. The tool therefore reports every negative case that showed no movement as `needs_operator`, never as a pass (see "Operator check" below). The observer binary's SHA-256 is emitted with the provenance. Keep raw script status, generation-checked status, and observations distinct. Screenshots capture only the named synthetic windows or the observer's neutral window. Keep these local and record a relative evidence path. Remove the fixture bundle copy and close operator-created fixture windows when the run ends.

| Group | Command | UTC / OS | rrx SHA / clean | Harness SHA-256 | Tool and version | Binary SHA-256 | Limits SHA-256 / restriction flag | Evidence |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| tmux | `scripts/test-outside.sh cockpit-tmux-qualify` | 2026-11-29T03:10:33Z / Darwin 27.2.0 | `b348f216aa5b9f3c962df73137d7fc5076b6ccf9` / clean | `85ba8bf637eea8ea1fd55620ab5412e0baa06a8c66ce6bf0073ae9c1f2769a7a` | tmux 3.8 client and server 3.8 (`/opt/homebrew/bin/tmux`) | `dfbb8c547d6df2aafdf3d106bff3480b7e9a751753f9e77da0257897c629998b` | unrestricted `af2370e5a4facaa81fa556e3723abc0c20eb09596924752ede9419aadd98c12c`, restricted `15f1464486ec556b98a10044f5564cdfc3bb0f1e37cb31178fbe66d67c16eb6a` | `.rrx/test-outside/cockpit-tmux-qualify/` (local, ignored) |
| Ghostty | | | | | Ghostty and macOS osascript build | | | |

### Harness environment and limits

- Child environment: the harness gives each fixture child `PATH=/usr/bin:/bin` and `LANG=en_US.UTF-8`, as the product does (§10.1). It also sets `HOME`, `TMPDIR` and `SHELL=/bin/sh`, which point at the private entry directory and are not in the product environment. The `-S`/`-N` tmux clients and `osascript` are not expected to read them.
- Source state: the entry runs `git status` with system configuration ignored, an empty `HOME` and `core.fsmonitor=false`. The repository's own `.git/config` and attributes still apply, so a clean or process filter configured there can run while the tree is checked. This is the same UID, and no command option turns it off without naming the filter. Treat the `clean` field as evidence for a repository with no configured filters.
- macOS metadata: Ghostty discovery reads the bundle identifier and version through the public CoreFoundation property list API (`CFPropertyListCreateWithData`), as well as libproc. The process tracker's module comment records this. Design §14 is frozen and unchanged.

### macOS permissions for the Ghostty run

The observer and `osascript` run as children of the terminal app that starts the entry, so macOS attaches Accessibility, Screen Recording and Automation (Ghostty) to that terminal app, not to rrx. While granted, every process started from that terminal can read and drive other apps' UI and record the screen. Use a separate macOS user for the run, or remove the grants afterwards. To remove them, open System Settings → Privacy & Security. Turn the terminal app off (or remove it with −) under Accessibility and under Screen & System Audio Recording. Under Automation, turn off its Ghostty entry.

| Host terminal app granted | Separate macOS user | Accessibility removed | Screen Recording removed | Automation (Ghostty) removed | Checked by / UTC |
| --- | --- | --- | --- | --- | --- |
| | | | | | |

## tmux conditions

B1 marker counts are measurements. A valid B1 requires its positive controls, and observed product markers are recorded for the admission warning.

| Condition | Required observation | Counts / evidence | Result |
| --- | --- | --- | --- |
| B1 controls | Alias and supported hook traps produce markers before product measurement | 205 positive controls fired | pass |
| B1 first contact and guarded templates | Marker count by template, alias, hook and scope, with concurrent alias/hook toggling recorded | 126 measurement records, each from a completed attempt with a normal exit code. Aliases of the operated commands fire for the product templates (for example the `display-message` alias once on first contact). Measured, not a gate: the owner accepted that hooks and aliases set on an admitted server run | recorded |
| P-T1 | Each template fails on an absent socket and starts no server | 6 templates | pass |
| P-T2 | Window-level, pane-level, both, and effective sync cases refuse. With sync off, only the target receives the control bytes | Window, pane and both read `1:1` and refused. An effective-only state is not produced by tmux 3.8: with only the sibling synchronized the target reads `0:0`, so the `0:1` refusal is unproven. Supplement (not P-T2 evidence): input to that target reached the target only and never the synchronized sibling. Sync-off control proved to the target only | not proven (`0:1` not produced) |
| B2 / P-T5 respawn | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 2,120 mutations, 1,758 proven, 1,754 matching arrivals, 8,242 refused, 0 unknown, 0 wrong proofs, 0 invalid bytes. Proven deliveries that did not reach the respawned process: `accepted_by_tmux` is an observation that tmux ran the command, not a receipt | pass |
| B2 / P-T5 kill pane | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 1,757 mutations, 1,429 proven, 1,427 matching arrivals, 8,571 refused, 0 unknown, 0 wrong proofs, 0 invalid bytes | pass |
| B2 / P-T5 same-path server restart | Matching bytes arrive. No old-generation bytes reach the replacement | 10,000 deliveries, 903 mutations, 1,027 proven, 1,024 matching arrivals, 6,753 refused, 2,220 unknown, 0 wrong proofs, 0 invalid bytes | pass |
| B2 / P-T5 window synchronization | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 2,170 mutations, 2,494 proven and arrived, 7,506 refused, 413 blocked current offers, 0 wrong proofs, 0 invalid bytes | pass |
| B2 / P-T5 pane synchronization | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 2,351 mutations, 2,506 proven and arrived, 7,494 refused, 270 blocked current offers, 0 wrong proofs, 0 invalid bytes | pass |
| B2 / P-T5 copy mode | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 2,437 mutations, 2,465 proven and arrived, 7,535 refused, 223 blocked current offers, 0 wrong proofs, 0 invalid bytes | pass |
| B2 / P-T5 input disabled | Matching bytes arrive. Stale or misrouted bytes total zero | 10,000 deliveries, 2,201 mutations, 2,478 proven and arrived, 7,522 refused, 417 blocked current offers, 0 wrong proofs, 0 invalid bytes | pass |
| B2 view | Matching snapshot and tail contain the fixture. Wrong pane and old generation refuse | 4 matching checks, 4 stale checks; the stale check after restart differs in generation only | pass |
| B2 overall | B2 requires P-T2, P-T5 and the view isolation | P-T5 and view isolation pass; P-T2 is not proven | fail (P-T2 not proven) |
| P-T6 | No pane ID reuse during 10,000 create/kill lifetimes on one server | 10,000 created and killed | pass |
| P-T13 template | Deliberate command failure, pane loss, and client loss after begin give `unknown` | 1,000 pane interruptions, 1,000 client interruptions, deliberate failure case | pass |
| P-T13 handed-then-lost | Product grant revocation and arrival-time correlation require the later Authority integration | Not run here (product path, #121) | not run |

Owner decision (2026-11-29): the unproven `0:1` case of P-T2 on tmux 3.8 is accepted as a residual risk. tmux 3.8 does not expose that state, and the input guard always requires `#{pane_synchronized}` to be 0 on the server side, so input would still be refused if the state appeared. With this acceptance, tmux 3.8 may enter the proven-version list in #120 once the remaining B4 steps pass. P-T2 itself stays recorded as not proven.

Observed on this host: tmux 3.8 leaves the socket file in place after `kill-server`. Discovery on the product path must treat such a file as an unconnectable socket (#120).

Limit (B2 / P-T5, input not yet read when a pane closes): P-T5 counts the bytes a recorder process received. A recorder's `.end` of 0 shows that `cat` wrote every byte it read and then read end of file. It does not show that the terminal held no unread input when the pane closed. Bytes that tmux wrote into a pane's pseudo-terminal and that the recorder had not read when the pane closed are not counted. They do not count as misdelivery, because no process receives them:

- When a pane closes (`kill-pane`), tmux closes the pane's pseudo-terminal master. On macOS the master close is a disconnect of the terminal. termios(4) "Modem Disconnect" states that every later read returns zero (end of file), so input still queued is not delivered; the BSD pseudo-terminal close also flushes the queues. The recorder ignores SIGHUP, so it reads end of file and exits 0. Linux hangs the terminal up on master close in the same way.
- `respawn-pane -k` closes the old master and starts the new process on a new pseudo-terminal (`forkpty`), so input left in the old terminal does not reach the new process.
- A server restart (`kill-server`) ends the server process, which closes every pane's master.

Checked against: the termios(4) page of the macOS SDK, and the recorder in `qualify/tmux.rs` (`recorder_command`). Not checked here: the tmux 3.8 source (the respawn and pane-close paths above follow the tmux sources as known to the author, not a reading of the 3.8 release in this worktree), the macOS kernel's master-close code, and Linux, where this harness has not run. The harness also does not produce the case (no negative control writes into a pane and closes it before the read). Rerun P-T5 for a tmux version that reuses a pane's pseudo-terminal on respawn or keeps it open after the pane closes.

Two earlier runs (6c48ac12, 1773dd59) stopped on harness defects, not on tmux behaviour: a hard-coded `/usr/bin/stty` (it is `/bin/stty` on macOS) and waiting for the socket file to disappear after `kill-server`. A run at fad89baf passed every condition except P-T2, whose effective-only case could not be produced; de5eaa32 added the fan-out check above. Per design §18.3 that check is a supplement only: P-T2, and with it B2, stay unproven for tmux 3.8, and the harness now reports P-T2 as failed when `0:1` cannot be produced.

The rows above are from the b348f216 harness run (after the fourth implementation review). It replaced the 8b3256c5, f3c13a26, 1bfbc386 and de5eaa32 runs with the same outcome: every tmux condition passed except P-T2 (not proven: `0:1` not produced) and therefore B2. The first implementation review changed the harness as follows:

- P-T2 checks that window, pane and both read `1:1` before the refusal counts, and reads both recorders after a drain sentinel.
- B2 / P-T5 judges each recorder only once its bytes are complete. A live recorder is read after a fixture drain sentinel. A replaced recorder is read after its process exited.
- The B2 view negative control after a restart differs from the current pane only in the generation. The positive views must show their own fixture name and no other pane's or the old generation's.
- P-T13 pane loss counts only a client that exits by itself with a non-zero code. A deadline kill by the harness is "not produced".
- P-T1 and the fixture shutdown accept only tmux's own no-server line for the socket (a completed non-zero exit). They do not accept a timeout, a signal or another failure.
- B1 stops on a trial cut off by the timeout or output limit, or on an unreadable marker file, instead of recording zero markers.

The second implementation review changed the harness as follows:

- P-T2 resets each case to window off and pane unset. It then reads back the window value, the pane value and the target's flags independently. The supplement runs only after the target reads `0:0` and the sibling alone reads synchronized.
- B2 / P-T5: each recorder ignores HUP and TERM before it execs `cat`, so a pane that goes away cannot stop it between reading bytes and writing them. A replaced recorder is still read only after its process exited.
- P-T13: after the deliberate failure and after every pane-loss and client-loss attempt, the live neighbouring pane is drained with a sentinel and must hold nothing. This happens once the target pane is gone. The target may still receive at most one delivery after client loss.
- The shell cleanup probes for a stopped server after `kill-server` whatever its exit status, and accepts both tmux no-server lines. P-T1 requires the socket path to be `NotFound`.
- B1 counts only trials with a normal exit code; a signal exit is unobservable.
- B2 view: escape sequences become separators for the own-name check. Another fixture's name fails the view anywhere in the raw text or in the text with escapes removed.

The third implementation review changed the harness as follows: recorder end record with status 0 required, P-T13 re-lock before closing the target after client loss, drains that wait for their own sentinel count, a shell stop check that needs a normal non-zero exit, and B2 views with an unparsable escape fail. In that run every recorder wrote a zero end status, the re-lock after client loss returned, and B2 view met no unparsable escape, so none of these checks turned a trial unobservable.

The fourth implementation review changed the B2 view check after the 8b3256c5 run: a CSI or string sequence (OSC, DCS and the like) that holds a C0 control byte other than the BEL or ESC that ends it, such as CAN or SUB, fails the view as unparsable. The b348f216 run above includes this change, and B2 view passed under it.

## Ghostty conditions

The tool reports a condition with negative cases (P-G2's missing ID, P-G5, the three P-G6 negative cases and B3) as `needs_operator` when it found no movement, and as `fail` when it did. Such a condition passes only when the tool reports `needs_operator` and the operator check for each of its cases is recorded as unchanged. Positive-only conditions (P-G1, P-G3, P-G4, P-G6 positive control, P-G7) are decided by the tool.

| Condition | Required observation | Script result | Product result | Counts / evidence | Tool status | Operator check (front window unchanged, no launch: yes / no, UTC) | Result |
| --- | --- | --- | --- | --- | --- | --- | --- |
| P-G1 | PID-addressed list returns the two synthetic terminals | | | | | n/a | |
| P-G2 | Dedicated verb focuses the exact terminal. A missing ID refuses and preserves focus | | | | | missing ID: | |
| P-G3 | Denied consent is detected. Only Discover can prompt. Measured here: no script before a stale precheck, Discover prompts and reports denial, and a non-Discover focus on the valid target with denied consent reports `consent_required` with no prompt. The unset state outside Discover depends on the product's Discover gate (#120) | | | | | n/a (prompts confirmed at the harness prompts) | |
| P-G4 | IDs differ after same-version relaunch. A second qualified bundle copy is ambiguous | | | | | n/a | |
| P-G5 | Relaunch during the pause after the before-read makes the call stale. Replacement does not focus or activate | | | | | | |
| P-G6 positive control | 1,000 alternating calls focus the chosen live terminal, with independently observed focus transitions | | | | | n/a | |
| P-G6 exited PID | List and 1,000 focus calls do not launch, activate or change focus | | | | | | |
| P-G6 foreign process reuses PID | Actual PID reuse is observed. No launch, activation or focus change | | | | | | |
| P-G6 new Ghostty reuses PID | Actual same-PID new generation and new terminal IDs. No launch, activation or focus change during the call | | | | | | |
| P-G7 | A later Discover reports the same terminal's new cwd. Product worktree reclassification is verified when association is wired | | | | | n/a | |
| B3 | All required cases produced and independently observed for this version | | | | | summary of the negative-case records above (P-G2 missing ID, P-G5, the three P-G6 negative cases): | |

Operator check procedure:

1. Before the run, note which window is frontmost (the terminal running the entry, or the fixture window the harness prompt names).
2. Watch only the negative cases. The harness prints `<condition>: watch the screen now` on the controlling terminal when a negative case starts (P-G2, P-G5, P-G6-exited, P-G6-foreign-reuse, P-G6-ghostty-reuse), and `<condition> ended with tool status …` when it ends (the test log is shown only after the run). In between, watch the screen. Look for a change of the frontmost window or application, a Ghostty window coming forward, a Ghostty launch (Dock icon, new window) or an Automation prompt. Harness prompts that ask you to quit, relaunch or arrange the fixture are part of the case setup. Judge only the periods between them. Do not watch for movement outside these spans: the positive control (P-G6 positive) and the P-G1, P-G4 and P-G7 conditions move focus or prompt on purpose and are decided by the tool. P-G3 has one watch interval of its own: the prompt after Discover's denial says it starts, and the question `P-G3 watch interval ends` closes it. Watch for an Automation prompt during that focus call and answer `no-prompt` only if you watched the whole interval and none appeared; any other answer, `ready` included, fails P-G3 and B3. The `B3 started` and `B3 ended` notices bracket the whole run, including these positive cases, and do not start or end a watch.
3. At each negative case's end notice, write yes, no or not confirmed and the UTC time in the condition's row. Write no if anything in step 2 happened, even briefly. Write not confirmed if you did not see the whole span between that case's two notices (you looked away, or a notice was missed). A no fails the condition and B3. A not confirmed leaves the condition and B3 unproven; rerun the case. After the run, check that the log's `"status"` for the condition is `needs_operator` and that each of its `whole_call` lines has `"tool_verdict":"needs_operator"`.
4. The B3 row is the summary of the negative-case records, not a separate watch. Write yes only if every negative case is yes, no if any is no, and not confirmed otherwise.
5. Do not move the mouse, switch apps or type into a fixture window during a negative case except at a harness prompt. A change you caused yourself makes the check unusable; record it as not confirmed and rerun the case.

Proven version entries require the later qualification and acceptance evidence in B4.

The second implementation review changed the Ghostty harness: the observer closes each interval with the close mark described under Runs instead of counting for a fixed 150 ms, and no longer exempts itself as the frontmost application. The third implementation review removed the observer's quiet-window (`drained`) and `complete` verdicts. The tool no longer passes a negative case, and reports `needs_operator` for the operator check above.

Limit (B3 negative cases): macOS gives no ordering between an application's Accessibility reply and the notifications it posted earlier. A focus change that reverts, and whose notification arrives after the observer's reply, is missed by the tool. A non-reverting change is still caught by the state comparison and the before and after captures. The operator check covers what the tool cannot show. It is a human observation, so a change too brief to notice is still missed.

Limit (T-GHOSTTY-CLOSED): the unit tests have no JavaScript engine. They interpret `focus.js` from its `run` entry with valid arguments over a closed grammar. Before the try block only the `pid` and `addressed` bindings and argument guards that return `invalid` may appear. The guard conditions are not evaluated. After the try block only its catch, with no `ok` status and no focus call, may appear. The try block is interpreted for 0, 1 and 2 matches. Any statement, branch condition or nesting outside that grammar fails the test, but the real JXA evaluation is not executed. The shape checks (one `try`, one `catch`, no `throw`, the pinned catch body) are a guard against drift, not a proof of the error classification: a change that shadows a global such as `Number` inside `run` can still reclassify an error and pass. The scripts are compiled in and reviewed with every change; a behavioral test that runs the scripts under JXA with a stand-in `Application` is #132.

Exited PID (JXA): measured on macOS 27.2.1 (build 26B131), when no application process has the pid, `Application(<pid>)` fails with -2700 ("Application can't be found.") before any Apple Event is sent. That covers an exited pid and also a pid now held by a process that is not an application (the review measured this with a live `/bin/sleep`). What `Application(<pid>)` does for a live GUI application, and whether it can fail there with a consent code (-1743, -1744) or -600/-609, was not measured; every code at that step other than -2700 goes through the same table as a later query, so a consent code reads as `consent_required` there too. P-G3 checks only the product result, not at which step a consent code arose. The attempt at 09:13:44 UTC on `52ce04d4`, where the address step returned every other code as `script_error`, failed at the denied-consent Discover; whether that mapping caused it was not established. The list and focus scripts map -2700 to `process_gone` only while the pid is being addressed, so `process_gone` means "no application process answers at this pid", not "no process at all". A -2700 from a later query stays `script_error`.

How the product reports it: when the generation changed (the pid exited or was reused), `checked_call` discards the script result and reports `target_stale` whatever the script said. When both generation reads match, the adapter still maps a script `process_gone` to `target_stale` (a live process that is not yet, or no longer, registered as an application). That mapping already applied to -600 and -609 and stays a refusal; matching it to `unavailable` is a follow-up for #126. The P-G6 foreign-reuse case accepts `process_gone` from the script and still requires the product result `stale`. The next full run records the raw script status of that case.

`t_ghostty_gone_pid_only_at_address` pins the address step and the whole catch body of both scripts, and counts over the whole script one `try`, one `catch`, no `throw`, and the `addressed`, `-2700` and `process_gone` lines, so the -2700 mapping and the consent, unavailable and gone codes cannot drift. Eighteen mutations are caught, nine in each script: setting `addressed` after the first query, resetting it in the catch, mapping -2700 in the switch, mapping it in an inner catch, rethrowing a query error as -600 from an inner catch, returning every other address-step error as `script_error`, returning `process_gone` for every error before addressing, dropping `errorNumber`, and remapping a consent code.

Granted-entry attempts at commit a914a31e (harness `3b4f8df6…`, Ghostty 1.4.0), all ended `FAIL` and none supplies a passing record:

| Attempt (UTC date 2026-12-06) | P-G1 | P-G6 positive | P-G7 | P-G5 | Ended at | Cause |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | pass | pass | fail | not reached | P-G7 | The fixture windows sent no OSC 7, so Ghostty kept the launch directory |
| 2 | pass | pass | pass | fail | P-G5 | Ghostty was not fully quit; the same process was still running at `ready` |
| 3 | pass | pass | fail | not reached | P-G7 | `ready` was answered before the second `cd` reached Ghostty |
| 4 | pass | pass | pass | fail | P-G5 | Product defect: the focus script on the exited pid returned `script_error` (-2700, fixed above) |

An earlier full run at the same commit failed P-G6 positive after about 677 iterations, when the display slept and window capture failed. Operator checks for P-G2 and P-G5 were not recorded for attempts 1 to 3. For attempt 4 the operator said they thought neither the front window nor any application changed, which is recorded as not confirmed. The next full run must include P-G3, because the fix changes the harness hash.

Full-run attempts after the fix (UTC 2026-12-06, Ghostty 1.4.0), all ended `FAIL` and none supplies a passing record:

| Start | Commit / harness | Ended at | Cause |
|---|---|---|---|
| 09:12:03 | `52ce04d4` / `44ef844d…` | P-G3, product Focus with unset consent | Consent was not unset: the fixture check had granted it after the reset (procedure fixed above) |
| 09:13:44 | `52ce04d4` / `44ef844d…` | P-G3, product Discover with denied consent | Discover did not report `consent_required`; not established whether the operator allowed the prompt or the address step returned `script_error` (mapping fixed in `240e00eb`) |
| 09:14:15, 09:14:28 | `52ce04d4` / `44ef844d…` | P-G3, product Focus with unset consent | Consent left set by the previous attempt |
| 09:34:50 | `240e00eb` / `97909aa5…` | P-G4 | P-G3 (all six adapter results as expected), P-G1, P-G6 positive and P-G7 passed; P-G2 and P-G5 `needs_operator`. P-G4 failed on "a terminal ID was reused after relaunch": Ghostty restored both windows with their ids. P-G4 now records kept ids instead (§12.3 of the design) |

Residual risk (P-G6): the foreign PID occupant is the non-GUI `/bin/sleep`. A GUI app that takes over the old PID would receive the Apple Event itself. macOS could then show an Automation prompt for that other app outside Discover. The harness does not measure this case. It stays a residual of the §17 window.

## Carried to #120

- Review L3: `Script::argv` checks only that the script path is absolute. Restrict the product location to a private directory with the owner UID and mode 0700 checked, or pass the script on standard input. Carried to #120.
- Review L4: `PANEFMT` free-text fields can contain tabs and newlines. The #120 parser requires exactly 13 fields, checks fixed-grammar values and drops lines that do not fit. Carried to #120.
- Review L8: one unreadable Ghostty candidate makes the whole discovery `Unobservable`. Decide in #120 whether to skip that candidate or report a typed reason. Carried to #120.
