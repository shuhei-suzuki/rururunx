# Issue 118 verification record

Conditions follow [the frozen cockpit design](../design/issue-117-cockpit-design.md#183-real-machine-conditions-status-of-every-item-not-run) and [R5-M3](issue-117.md#items-carried-into-implementation). Fill in the empty result cells from a host run. A blank cell denotes an unproven condition. A dirty-tree or short-count run is diagnostic evidence.

## Runs

Run the entry in the foreground with Bash 3.2 or later, an absolute `TMPDIR` and cached dependencies for the pinned Rust toolchain. Replace `<worktree>` with the absolute path.

- `/bin/bash <worktree>/scripts/test-outside.sh cockpit-tmux-qualify`. Uses the fixed Homebrew tmux path on macOS (`/opt/homebrew/bin/tmux` on arm64 and `/usr/local/bin/tmux` on Intel). Uses `/usr/bin/tmux` on Linux. The recorder runs in a private server with `-S <temp>/s -f /dev/null`. The full default is 10,000 deliveries per P-T5 cohort. To run a short diagnostic build change `STRESS_DELIVERIES_PER_COHORT` and record the count and harness hash from that build.
- `/bin/bash <worktree>/scripts/test-outside.sh cockpit-ghostty-qualify`. Requires a dedicated macOS GUI session, a controlling terminal, Ghostty with two separate visible synthetic windows named `rrx-118-a` and `rrx-118-b`, Apple Swift compiler tools, Accessibility permission for the observer, Screen Recording permission for window capture, and the operator's Automation consent action. Start with consent unset so Discover can prompt, then deny and explicitly enable it. Follow the fixture prompts for the two directory changes, relaunch and the second bundle copy. The same-PID cases use bounded cycling of owned children. A missing fixture, permission, PID reuse, or independent observation fails B3. Run from a terminal separate from the two Ghostty fixture windows.
- `/bin/bash <worktree>/scripts/test-outside.sh rrxd-endpoint`. Runs the #119 endpoint selection after its endpoint tests are integrated. Requires local Unix sockets.

The entry prints each log path under `.rrx/test-outside/<name>/`. Copy the `RRX_QUALIFY` fields and counts into this record. The Ghostty observer records workspace launch and activation events and Accessibility focus events from before the script child starts through its exit and the notification drain. Keep raw script status, generation-checked status, and observations distinct. Screenshots capture only the named synthetic windows or the observer's neutral window. Keep these local and record a relative evidence path. Remove the fixture bundle copy and close operator-created fixture windows when the run ends.

| Group | Command | UTC / OS | rrx SHA / clean | Harness SHA-256 | Tool and version | Binary SHA-256 | Limits SHA-256 / restriction flag | Evidence |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| tmux | | | | | client and server | | | |
| Ghostty | | | | | Ghostty and macOS osascript build | | | |

## tmux conditions

B1 marker counts are measurements. A valid B1 requires its positive controls, and observed product markers are recorded for the admission warning.

| Condition | Required observation | Counts / evidence | Result |
| --- | --- | --- | --- |
| B1 controls | Alias and supported hook traps produce markers before product measurement | | |
| B1 first contact and guarded templates | Marker count by template, alias, hook and scope, with concurrent alias/hook toggling recorded | | |
| P-T1 | Each template fails on an absent socket and starts no server | | |
| P-T2 | Window-level, pane-level, both, and effective sync cases refuse. With sync off, only the target receives the control bytes | | |
| B2 / P-T5 respawn | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 / P-T5 kill pane | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 / P-T5 same-path server restart | Matching bytes arrive. No old-generation bytes reach the replacement | | |
| B2 / P-T5 window synchronization | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 / P-T5 pane synchronization | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 / P-T5 copy mode | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 / P-T5 input disabled | Matching bytes arrive. Stale or misrouted bytes total zero | | |
| B2 view | Matching snapshot and tail contain the fixture. Wrong pane and old generation refuse | | |
| P-T6 | No pane ID reuse during 10,000 create/kill lifetimes on one server | | |
| P-T13 template | Deliberate command failure, pane loss, and client loss after begin give `unknown` | | |
| P-T13 handed-then-lost | Product grant revocation and arrival-time correlation require the later Authority integration | | |

## Ghostty conditions

| Condition | Required observation | Script result | Product result | Counts / evidence | Result |
| --- | --- | --- | --- | --- | --- |
| P-G1 | PID-addressed list returns the two synthetic terminals | | | | |
| P-G2 | Dedicated verb focuses the exact terminal. A missing ID refuses and preserves focus | | | | |
| P-G3 | Denied consent is detected. Only Discover can prompt | | | | |
| P-G4 | IDs differ after same-version relaunch. A second qualified bundle copy is ambiguous | | | | |
| P-G5 | Relaunch during the pause after the before-read makes the call stale. Replacement does not focus or activate | | | | |
| P-G6 positive control | 1,000 alternating calls focus the chosen live terminal, with independently observed focus transitions | | | | |
| P-G6 exited PID | List and 1,000 focus calls do not launch, activate or change focus | | | | |
| P-G6 foreign process reuses PID | Actual PID reuse is observed. No launch, activation or focus change | | | | |
| P-G6 new Ghostty reuses PID | Actual same-PID new generation and new terminal IDs. No launch, activation or focus change during the call | | | | |
| P-G7 | A later Discover reports the same terminal's new cwd. Product worktree reclassification is verified when association is wired | | | | |
| B3 | All required cases produced and independently observed for this version | | | | |

Proven version entries require the later qualification and acceptance evidence in B4.
