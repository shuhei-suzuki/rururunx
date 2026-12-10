# Issue 120 verification

## Step A — tmux adapter

The implementation starts with an empty shipped pin list. The outside entry
uses a test-only pin for its own isolated server. Test output records the
client and server versions, binary SHA-256, source commit, harness SHA-256,
limits digest and restriction flag. The release binary must omit the marker
`rrx-tmux-adapter-test-only-pin-issue-120`.

## Implementation-session checks

Rust formatting, Bash 3.2 and JavaScript syntax, and whitespace checks passed.
The five exact outside test names were checked against the Rust fixture names.
The existing outside entry functions matched the baseline.

## Host tests and mutations

All Rust tests and mutations below are **not run** in the implementation
session. Run `cargo test -p rrx --locked --offline --lib` and the repository's
local formatting, Clippy and build checks. The cockpit server and projection
tests cover the existing WebSocket, Authority, private socket and overview
consumers. Run the mutations one at a time and restore each change before the
next.

| Condition | Test coverage | Mutation to run |
| --- | --- | --- |
| T-TMUX-ENV | The version and server command builders both clear the environment and provide fixed PATH and LANG | Omit `env_clear` or add a third variable |
| T-SPAWN | The blocking collector returns the output of a child that exits; at the deadline, on stop, over the output bound and for a child that closes its output but keeps running it kills the child and returns only after it is reaped; a dropped uncollected child is reaped; the merged pipe carries stderr; a stopped client returns after its collector | Skip the kill at the deadline or on stop, skip the output bound, return before the wait, or leave stderr off the merged pipe |
| T-SOCK | Reject symlink directories and entries, extra links, unsafe modes, invalid names and a foreign reported bind path. The ACL parser refuses an ACL even when the mode field ends in `@` | Follow symlinks, allow link count above one, ignore the directory mode or ACL, or skip the reported bind path comparison |
| T-ADMIT | Warning before the interactive answer and no server call before confirmation. Unadmit before first contact prevents spawn; unadmit during contact waits and prevents registration. Later operations recheck the directory and socket and drain commands committed before revocation. A fake hook holds `prepare` after its lstat: unadmit there leaves the later commit refused with zero spawns. A hook holds the spawn after the commit and a second gate holds the launched child: unadmit stays pending before the spawn and again while the launched child runs, for first contact and for input; first contact does not register, and a committed input still completes. A pane-guard refusal keeps the admission and another pane of the generation accepts input; a generation-guard refusal expires it and later commands spawn nothing. A restart from a live admission resolves no token and sends nothing; after its own admission it observes the same pane under a new token that resolves and accepts input, while the old token is refused | Move first contact into preparation, remove the locked ticket check or registration check, omit the per-command lstat, release the flight at the launch instead of after the wait, complete unadmit without its flight barrier, expire on a pane refusal, keep the admission after a generation refusal, or share the registry or key with a restarted adapter |
| T-PROVEN | Cross-pair and changed-digest refusals, qualification limits in the digest, restricted input refusal before spawn and a passing ASCII/control frame. Every shipped pin needs exactly one index row whose evidence cell names exactly one record section with exactly one client, server, flag, digest and commit item, each matching the pin; a conflicting second value of any item, a second section of the id at any heading level and a second index row are refused | Match client and server independently, omit a digest term, skip the restricted byte check, accept an empty evidence cell, a record of another digest or pair, a missing record or one without its commit, check items by presence instead of once each, or accept a duplicate section or row |
| T-UNKNOWN | A lost fake client stops once and yields unknown. A launch error, after the commit, refuses: first contact registers nothing and the slot can be admitted again; input refuses with `unavailable`, a snapshot refuses, the admission stays, no flight is left, zero clients start and nothing is resent. Existing Authority tests check that unknown invalidates the originating grant | Report acceptance on a lost client, report a launch error as unknown or accepted, retry the launch, keep the flight, expire the admission on it, or register after it |
| T-STALE | Tokens with another pane, generation or key refuse. A proven snapshot that returns after the pane identity changes is dropped | Omit a tested field from the HMAC or accept capture without the final identity recheck |
| T-SANITIZE | A proven fake snapshot and raw control-string fixtures retain text, line breaks and SGR. OSC, device reports, switches and controls are removed | Return raw snapshot contents or accept arbitrary CSI finals or OSC bodies |
| T-INFER | A current visible match is labelled inferred with rule and time. When the prompt scrolls beyond the last non-empty lines the next observation clears it | Preserve the previous match or inspect more than the visible line budget |
| PANEFMT | A cwd or title holding a newline followed by a complete row without the call's marker or with another call's marker, a tab inside a value, a malformed target id or an invalid flag makes the whole listing unavailable. The observed row then shows `observation_unavailable` without a token, the admission stays live and the forged pane is never tailed. When the first listing after admit is the bad one, the server row reads `admitted (observation_unavailable)`, no terminal row or token exists, only the listing ran, and the next proven listing restores the server row and its pane | Accept a row without the call's marker, keep the other rows of such a listing, accept surplus fields or skip the fixed grammar, keep the previous observation, expire the admission, mark only an existing observation as failed, or keep the server unavailable after a proven listing |
| Overview | A terminal list over the budget ends with `terminals_partial` and the omitted count; rows carry `observed_at_ms` and `observation_ttl_ms`. The page rechecks the drawn terminal rows every second and redraws when one expires, so a row past its TTL shows `unknown (observation_stale)` without View while reads are pending, failing or dropped (headed browser check) | Drop the marker, miscount the omitted entries, omit the time or TTL; in the page, remove the one-second recheck or redraw only on overview replies |
| T-TMUX-CMDSET, T-TMUX-GUARD, T-TMUX-RESULT | The generation terms appear only in the outer condition, the pane and input terms only in the nested one; the two refusal lines classify separately; the list template cannot report a pane refusal; list rows need the call's row marker | Move a term between the guards, merge the refusal lines, accept a pane refusal from the list, or accept a row without the marker |

The macOS unit test sets an ACL granting search, add-file and delete-child
rights on a 0700 fixture and repeats the refusal with an extended attribute
present. On Linux verify the POSIX ACL attribute and no-ACL cases on the
host's socket filesystem. Confirm that stale paths are shown without a
tmux connection.

## Real-machine conditions

Run `/bin/bash scripts/test-outside.sh cockpit-tmux-adapter` on a clean
source tree with the fixed tmux installation. The entry selects five exact
tests and uses `-S <temp>/s -f /dev/null` for fixtures.

| Condition | Evidence | Status |
| --- | --- | --- |
| P-T4 | Bind path through the direct path, hard link and symlink, stale pathname after shutdown where present, changed inode/generation after restart, stale adapter handle refusal with zero spawns | not run |
| P-T7 | Byte-exact 0x00–0xFF through the product input path, with the recorder drained by a sentinel | not run |
| P-T7 restricted | Entire reserved byte set delivered byte-exactly. Each other byte refuses a mixed frame before spawn | not run |
| P-T8 | Target screen markers and dimensions in normal, alternate, copy mode and a resized non-active pane. Equal-nonce pane text cannot forge either refusal line or duplicate the proof. Compare the same modes against a Ghostty tmux client on the host. The test records `P-T8-adapter` and then always fails with `not proven`, so the entry cannot pass on the adapter part alone. The comparison is the separate `cockpit-tmux-visual` entry (procedure below). P-T8 passes only with `P-T8-adapter` pass from `cockpit-tmux-adapter` and `P-T8-visual` pass from `cockpit-tmux-visual`, both at the same commit and limits digest; the adapter entry's own `P-T8-visual-required` line is not a P-T8 result, and that entry always ends `FAIL` (4 of 5 tests) | not run |
| P-T9 | Maximum input frame fits the WebSocket message limit and reaches the recorder byte-exactly with either pin restriction | not run |
| P-T14 | Read the guarded list before and after synthetic visible output and record whether decimal last-output time advances | not run |
| Headed Chrome | On the qualified fixture path, check the authenticated overview, stale listing, view, grant, delivery, revocation and console/network results | not run |

P-T8 visual procedure. Run `/bin/bash scripts/test-outside.sh cockpit-tmux-visual` from a terminal (it needs the controlling terminal) wider than the fixture pane, on a clean source tree. The harness prints an `attach-session` command with `-N`, `-f read-only` and the fixture session; run it in a new Ghostty window, then do not type into or resize that window. `ready` is accepted only when exactly one client is attached, it is read-only and the terminal type it reports itself (XTVERSION, `client_termtype`) starts with `ghostty ` (ASCII case ignored) followed by a version that is not empty after trimming spaces (the log records it with `TERM`; `TERM=xterm-ghostty` alone, or a type without a version, is refused). The Ghostty reference is identified by that reported version only; no binary hash is taken, because a tmux client cannot name the Ghostty process that runs it. The record counts for B4 only if the reported version is one with a passing B3 record in `doc/verification/issue-118.md`. The client is identified with its tty, pid and creation time (a client missing any of them is refused), so a client that re-attaches from the same window is a different client. For the normal screen, the alternate screen, copy mode and the pane resized while not active (its height must become smaller than just before the resize and differ from its sibling), the harness writes a marker into the bottom-right cell, shows the product snapshot with its size and cursor, and asks `same` or `different`. The cursor is not compared for the inactive pane, where the tmux client draws none. An answer counts only if the same client is attached before the frame is shown and after the fresh capture that follows the answer, and a fresh snapshot is unchanged after it; each answer is logged with the mode, size, cursor, the alternate-screen and mode flags and the SHA-256 of the shown cells. For B4, pair this log with the `cockpit-tmux-adapter` log only when both name the same commit, limits digest and tmux client and server versions (each test's first record). The shown frame is the sanitized product snapshot drawn by the controlling terminal, not the browser view. Limit: a `SIGTERM` sent to the entry's PID alone does not reach the test while it waits on the terminal; stop with `stop` or Ctrl+C. Mutations: emitting pass when one mode is `different` (kept in the test comment, needs a host run); the unit test `p_t8_reference_is_one_read_only_ghostty_client` caught accepting a second client, a writable client, a client that reports another terminal, `TERM=xterm-ghostty` without a reported type, a reported type without a version, a version of only spaces, a case-sensitive type match, and a client without a tty, pid or creation time (8 of 8). The unit test `p_t8_re_attached_client_is_another_client` caught comparing the tty only, accepting a second client, and accepting the reference beside another client (3 of 3).

The guard has two nonce refusal lines and neither names the failed term.
`refused-generation` comes from the outer condition, which holds only the
generation terms; the adapter expires the admission when it receives that
line with a successful client exit. `refused-pane` comes from the nested
pane condition; it stops only that snapshot, tail or input with
`target_stale` and keeps the admission. A missing pane is expected to fail
the nested `-t` lookup, so the client exits non-zero and the reply is
unknown; the host qualification confirms this for the nested form.
Inference matches fixed confirmation prompts for the two known agents and
uses the latest visible prompt or a recognised confirmation footer.

P-T8 logs the adapter result separately from the visual Ghostty comparison.
P-T14 publishes last activity only after an advancing value is qualified.
The accepted residual for the tmux 3.8 P-T2 `0:1` case is recorded in
`issue-118.md`.

This step uses the existing full canonical digest from `cockpit/limits.rs`
in both tmux harnesses and in admission. The earlier tmux harness reported
a narrower digest. B4 evidence must name the exact client/server pair and
the current digest. Re-collect the applicable qualification evidence for
that digest before adding a pin.

### Host runs (2026-11-30, macOS, tmux 3.8, `/opt/homebrew/bin/tmux` SHA-256 `dfbb8c547d6df2aafdf3d106bff3480b7e9a751753f9e77da0257897c629998b`)

| Entry | SHA | Result |
| --- | --- | --- |
| `cockpit-tmux-adapter` | `d67b8102` | P-T4, P-T7, P-T7 restricted, P-T9, P-T14 and P-T8-adapter pass; the stale socket after a restart reads `unconnectable` (5 tests passed; P-T8 was then counted as passed without the Ghostty comparison, fixed at `df0e0efe`) |
| `cockpit-tmux-adapter` | `df0e0efe` | P-T4, P-T7, P-T7 restricted, P-T9, P-T14 and P-T8-adapter pass; P-T8 fails as not proven (no Ghostty comparison), as intended; 4 of 5 tests passed |
| `cockpit-tmux-qualify` (#118 harness with the nested guard) | `df0e0efe`, harness SHA-256 `aa8bef621b34fcb1edd3617c86fe01e2d2339e055d7e02bbda0c9c23d970f399` | B1 (measured), P-T1, P-T5, B2 view, P-T6 and P-T13 pass; P-T2 not proven (`0:1` not produced; accepted residual), so B2 fails. P-T5 over 7 cohorts of 10,000 deliveries: 0 wrong proofs and 0 invalid bytes; the server-restart cohort was refused as `refused-generation` (6,576) and the pane cohorts as `refused-pane` (respawn 7,949, kill pane 8,418, window sync 7,498, pane sync 7,510, copy mode 7,495, input off 7,515), so the nested guard separates the two on the real server |

### Host runs (2026-12-07, macOS, tmux 3.8, same binary SHA-256, at the #123 merge `85d0f0dbbd84a20b009c7cd79232f862f2cfa9ec`)

Limits digests: unrestricted `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`, restricted `d7d5fd6e6ed717c84ba716fefbfb9dd7cc2634351360fdf01ed9678b5f77e17e`. Logs are under `.rrx/test-outside/` (not committed).

| Entry | Result |
| --- | --- |
| `cockpit-tmux-qualify`, harness SHA-256 `23d6a9854216790c7d51f2e75e9ba2df41914f68b46ca364d1e23e571203b1b0` | Entry `FAIL`, as on `df0e0efe`: B1, P-T1, P-T5, B2 view, P-T6 and the P-T13 template part pass (the handed-then-lost part is not run); P-T2 not proven (`0:1` not produced; accepted residual), so B2 fails. P-T5 over 7 cohorts of 10,000 deliveries: 0 wrong proofs and 0 invalid bytes; restart refused as `refused-generation` 6,316 (and `refused-pane` 1), the pane cohorts as `refused-pane` (7,209 to 7,537) |
| `cockpit-tmux-adapter` | Entry `FAIL`, as intended: P-T4, P-T7, P-T7 restricted, P-T9, P-T14 and P-T8-adapter pass (4 of 5 tests); P-T8 not proven (no Ghostty visual comparison) |

### Host runs (2026-12-08, macOS, tmux 3.8, same binary SHA-256, at `d667a6fe6e5b13bb897cace78c77f4672223066b`)

Limits digest: unrestricted `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`. Harness SHA-256 `35239644005128360b1875ce2549018e4357afe208fd55c28adaeae4ff452548` for both entries. Logs are under `.rrx/test-outside/` (not committed).

| Entry | Result |
| --- | --- |
| `cockpit-tmux-visual` (2026-12-08T00:51:28Z) | `PASS (1 test)`: one read-only client, `client_termname` `xterm-ghostty`, `client_termtype` `ghostty 1.4.0` (the Ghostty version with a passing B3 record in `issue-118.md`). Answers `same` for normal (60x27, cursor 0,0), alternate (60x27, cursor 0,0), copy mode (60x27, cursor 0,0) and resized while not active (60x7, cursor not compared); `P-T8-visual` pass |
| `cockpit-tmux-adapter` (2026-12-08T00:59:34Z) | Entry `FAIL`, as intended: P-T4, P-T7, P-T7 restricted, P-T9, P-T14 and `P-T8-adapter` pass (4 of 5 tests); `P-T8-visual-required` not proven by that entry |

P-T8 passes for client `tmux 3.8`, server `3.8` and this digest: `P-T8-adapter` and `P-T8-visual` both pass at this commit.

B4 status for this pair and digest: not yet met. P-T13 has passed only its template part (pane loss, client loss, deliberate failure); its handed-then-lost part with revocation (1,000 counted runs, bytes read after the completion matched against the completion list, design §18.3.1, in `cockpit-tmux-adapter`) has not run on any route (`revocation: not_run_product_path_required` in the qualify log). No tmux entry is pinned until that part is recorded.

### Host run of the P-T13 handed-then-lost part (2026-12-08, macOS, tmux 3.8, same binary SHA-256, at `47907be8419353498dc4d1b036402e826520f5d7`)

Command: `/bin/bash scripts/test-outside.sh cockpit-tmux-adapter` from a clean worktree. Limits digest: unrestricted `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`. Harness SHA-256 `e24bd3c3b894d2f40d82d004dd006dd764b9b0448e95b8886e8c8ba35a61e45d`. Log under `.rrx/test-outside/` (not committed).

| Entry | Result |
| --- | --- |
| `cockpit-tmux-adapter` (2026-12-08T05:01:44Z) | Entry `FAIL`, as intended: 5 of 6 tests pass (P-T4, P-T7 with its restricted set, P-T9, P-T14 and P-T13 handed-then-lost); the P-T8 test fails because `P-T8-visual-required` is not proven by that entry, although its `P-T8-adapter` condition passes |
| `P-T13-handed-then-lost` | `pass`: 10 control runs (insertion only, each delivery accepted and received once), swap control rejected by the judge, 1,000 counted runs, 0 not produced. In every counted run both clients were killed by the harness stop and reaped before the revocation returned, the completion listed exactly the two deliveries as `unknown`, and each pane's bytes, read only after the completion, were its own delivery's payload once |

Two harness defects found by the first host runs at `1c3f273a` and `7c43113e` were fixed before this run, and neither changes the product: the test-only view recorded its first frame as seen only after asking for the grant (refused `FrameStale`), and a recorder whose pane process was `cat` itself could not stay stopped because the tmux server resumes a stopped pane process (the recorder's `cat` is now a child of the pane's shell).

Re-run after the round 2 review fixes at `ad2fff0e0acadb4a20d6dbedabf8b4defaf6f6b7` (2026-12-08T08:04:28Z, harness SHA-256 `0d76052e1cd8b4ad210c218b4142859ef23c62ffc1bfad047d112f20dc6002d9`, same command, tmux binary and limits digest): the same result, entry `FAIL` only through the P-T8 visual condition, and `P-T13-handed-then-lost` `pass` with 10 control runs, the swap control rejected, 1,000 counted runs and 0 not produced. Each counted client was now also required to have been stopped at the harness's own request and to have ended by `SIGKILL`.

Re-run after the round 3 review fixes at `82a59835e7a6ec2abdb6dae61ba70f8772aead0e` (2026-12-08T08:31:43Z, harness SHA-256 `d0fce5e6062abdb39caf8a2c28400f2a271f6499c247e57e5dd3ee6eea602f12`, same command, tmux binary and limits digest): the same result, entry `FAIL` only through the P-T8 visual condition, and `P-T13-handed-then-lost` `pass` with 10 control runs, the swap control rejected, 1,000 counted runs and 0 not produced. A stop now counts as the harness's own only if the probe set the shared flag first.

Final re-run after the round 4 review fixes at `a576f3fd03fd51bcec60db0d33940dac54294916` (2026-12-08T08:50:19Z, harness SHA-256 `543a0b36136314e167716e6bbf9ab2532a492243a70786e264b70bbbedc36a1e`, same command, tmux binary and limits digest): the same result, entry `FAIL` only through the P-T8 visual condition, and `P-T13-handed-then-lost` `pass` with 10 control runs, the swap control rejected, 1,000 counted runs and 0 not produced.

Local checks at `a576f3fd`: `cargo fmt --all -- --check` and `cargo clippy --locked --workspace --all-targets -- -D warnings` pass; the 5 harness unit tests pass (`p_t13_judge_matches_bytes_to_the_completion`, `p_t13_judge_matches_outcomes_to_kill_causes`, `p_t13_listed_clients_reaped_before_the_return`, `p_t13_fault_follows_send_keys`, `t_spawn_probe_reports_stop_and_reap`); the cockpit library tests passed (241) at `1c3f273a`, before the later harness-only changes.

Harness mutations at `a576f3fd`, each run against the unit tests named in its row (21 of 21 caught):

| Mutation | Result |
| --- | --- |
| The judge skips the matcher | caught |
| The matcher accepts bytes of any delivery | caught |
| The matcher drops the refused-disjoint check | caught |
| The matcher drops the repeat check | caught |
| The matcher drops the per-pane exactly-once check | caught |
| The judge drops the counted completion listing | caught |
| The judge drops killed-means-unknown | caught |
| The judge drops the counted stop cause | caught |
| A set-aside completion accepts an unstarted entry | caught |
| A set-aside completion accepts a repeat | caught |
| `stopped_by_probe` ignores the request | caught |
| `stopped_by_probe` ignores the signal | caught |
| The probe claims a stop the product asked for first | caught |
| The set-aside reap check ignores the return | caught |
| The probe never records the request | caught |
| The judge drops the control accepted check | caught |
| The judge drops the set-aside completion check | caught |
| The fault is inserted after the begin line | caught |
| The probe reports a stop for any other failure | caught |
| The probe reports a stop for a child that exited by itself | caught |
| The probe reports the deadline for a requested stop | caught |

Implementation review of the harness: round 1 by Sol (implementation) and Opus (security and contract), rounds 2 to 5 on the fix diffs. Opus approved at round 2 (no exploitable weakness; the product `spawn.rs` returns the same results and kills and reaps children as before). Sol's round 5 left two Low items, recorded with the other items not fixed below; none affects the judge's evidence for a counted run.

Items not fixed (harness only, no product change):

- A recorder whose pane was created but whose start check then failed is not tracked, so its `cat` exit is not confirmed (the server stop ends it). Medium, cleanup on a path that has already failed.
- `ps` calls in the recorder stop check get the fixed command bound rather than the time left. Low.
- A `ready` seen only after the 1 s bound is accepted rather than set aside; that run is still judged in full. Low.
- The reap-before-return negative control uses equal reap instants for both deliveries. Low.

The P-T13 handed-then-lost part is now recorded for client `tmux 3.8`, server `3.8` and the unrestricted digest at these commits. Its harness hash differs from the 2026-12-08 records above, so the tmux entries were re-run at one commit (`a324fcca`, below) before B4 was assessed; the pin commit itself changes only `limits.rs` and records.

### Host runs for the pin (2026-12-08 and 2026-12-09, macOS, tmux 3.8, same binary SHA-256, at `a324fcca6601429af703f75d98b6d46d88f1e4ed`)

Limits digest: unrestricted `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`; the restricted P-T7 set in the adapter run is at the restricted digest `d7d5fd6e6ed717c84ba716fefbfb9dd7cc2634351360fdf01ed9678b5f77e17e` and is not part of the unrestricted `E-tmux-3-8` entry. Logs (not committed): `.rrx/test-outside/cockpit-tmux-qualify/run.cgergB`, `.rrx/test-outside/cockpit-tmux-adapter/run.LIxWtg`, `.rrx/test-outside/cockpit-tmux-visual/run.mMk4N1`.

| Entry | Result |
| --- | --- |
| `cockpit-tmux-qualify` (2026-12-08T09:45:59Z), harness SHA-256 `72d9d8d5504903d92ff8a11735473decd5a1050b430a0ea3457075771f078376` | Entry `FAIL`, as before: B1 (205 positive controls), P-T1, P-T5, B2 view, P-T6 and `P-T13-template` pass; P-T2 not proven (`0:1` not produced; accepted residual), so B2 fails. P-T5 over 7 cohorts of 10,000 deliveries: 0 wrong proofs and 0 invalid bytes; restart refused as `refused-generation` 6,576 (and `refused-pane` 2), the pane cohorts as `refused-pane` (7,499 to 8,213). The template part's revocation case is recorded there as `not_run_product_path_required`; it is the handed-then-lost part of the adapter entry |
| `cockpit-tmux-adapter` (2026-12-08T10:08:22Z), harness SHA-256 `543a0b36136314e167716e6bbf9ab2532a492243a70786e264b70bbbedc36a1e` | Entry `FAIL`, as intended: 5 of 6 tests pass (P-T4, P-T7 with 256 of 256 bytes and its restricted set, P-T9, P-T14 with an advancing decimal value, and `P-T13-handed-then-lost` with 10 control runs, the swap control rejected, 1,000 counted runs and 0 not produced); the P-T8 test fails because `P-T8-visual-required` is not proven by that entry, although `P-T8-adapter` passes |
| `cockpit-tmux-visual` (2026-12-09T08:15:39Z), harness SHA-256 `543a0b36136314e167716e6bbf9ab2532a492243a70786e264b70bbbedc36a1e` | `PASS (1 test)`: one read-only client, `client_termname` `xterm-ghostty`, `client_termtype` `ghostty 1.4.0` (the Ghostty version with a passing B3 record in `issue-118.md`). Answers `same` for normal (60x27, cursor 0,0), alternate (60x27, cursor 0,0), copy mode (60x27, cursor 0,0) and resized while not active (60x7, cursor not compared); `P-T8-visual` pass |

P-T8 passes for client `tmux 3.8`, server `3.8` and this digest: `P-T8-adapter` and `P-T8-visual` both pass at this commit. P-T13 passes: the template part and the handed-then-lost part, both at this commit.

## Implementation review round 1 (fixed at `d67b8102`)

Fixes from the initial implementation review. All tests and mutations below
are **not run** in the writing session; the orchestrator runs them on the
host.

| Finding | Change | Tests | Mutations to run (not run) |
| --- | --- | --- | --- |
| Spawn error after the commit was `refused` | `start_guarded` turns a spawn error after `Registry::commit` into an `Unowned` client whose reply is unknown, for every template. The flight ends with that reply | `t_unknown_spawn_error_after_commit_is_unknown_without_resend` | Map the spawn error back to a refusal; resend after it; keep the flight |
| A pane refusal expired the whole admission | Outer generation-only guard with `refused-generation`; nested pane/input guard with `refused-pane`. Only the former expires | `t_admit_pane_refusal_keeps_the_generation_and_generation_refusal_expires_it`, `t_tmux_cmdset`, `t_tmux_guard`, `t_tmux_result` | Expire on `RefusedPane`; do not expire on `RefusedGeneration`; move a pane term into the outer condition; merge the two lines |
| A free-text newline could add a `PANEFMT` row | Per-call row marker as the first field; one bad line makes the listing unavailable | `panefmt_rows_need_the_call_marker`, `panefmt_one_bad_row_makes_the_whole_listing_unavailable` | Accept a line without the marker; drop only the bad line; expire the admission on a bad listing |
| A kept page showed expired inferences and View | Rows carry `observed_at_ms` and `observation_ttl_ms`; the page shows expired rows as `unknown (observation_stale)` without View, and a View button drawn earlier rechecks the TTL on click | `overview_marks_a_partial_terminal_list_and_carries_the_ttl` (server fields); headed browser check | Omit either field; in the page, keep the inferred state or the View button past the TTL |
| An over-budget terminal list was cut silently | Final `terminals_partial` item with the omitted count, shown by the page | `overview_marks_a_partial_terminal_list_and_carries_the_ttl` | Drop the marker or miscount |
| T-ADMIT orderings | Fake hooks after the per-command lstat and between commit and spawn; restart from a live admission | `t_admit_unadmit_after_lstat_before_commit_spawns_nothing`, `t_admit_unadmit_between_commit_and_spawn_waits_for_the_child`, `t_admit_restart_with_a_live_admission_sends_nothing` | Drop the admission check in `Registry::commit`; take the flight after the spawn; complete unadmit without the barrier; share the registry with a restart |
| P-T8 passed without the Ghostty comparison | `p_t8_snapshot_modes_size_and_markers` records `P-T8-adapter` and fails with `not proven` | Outside entry (host) | Return `Ok` or emit `pass` for `P-T8-visual-required` |
| T-PROVEN accepted an empty evidence cell | `pin_evidence` requires a named record with the same pair, flag, digest and a commit | `t_proven_pin_index_names_a_matching_record` | Accept an empty cell, another digest or pair, a missing record, or no commit |

The closed template set keeps its six operations; the guard shape differs
from the single `COND` of the frozen design. The nested pane condition is
part of a string that tmux parses, so its `$` session id sits inside single
quotes, where tmux performs no expansion; the values still pass the closed
value grammar and contain no quote. Because the argv of every guarded
template changed, the #118 harness now expects `RefusedPane` for the
synchronization and same-server stale-view cases and `RefusedGeneration`
for the old-generation stale view, records refusal counts by class in
P-T5, and finds the begin line inside the nested brace block for P-T13.
Re-run `cockpit-tmux-qualify` (B1, P-T1, P-T2, P-T5, B2-view, P-T13) and
`cockpit-tmux-adapter` on the host before any pin; earlier evidence does
not cover the nested form.

A spawn error after the commit left no handle in this round, so unadmit
could not wait for a client the OS may have started before the error.
Round 2 replaces this path: see below.

## Implementation review round 3 (on `628fe60b`)

The review ended at its third round. Only the findings that change what the
product shows or holds were fixed; the test-strength finding (the stop and
first-query T-ADMIT cases do not detect releasing the flight before the
child is reaped) and the T-PROVEN heading Low were recorded in #126.

- The page re-checks which terminal rows are current by position, not by
  their count, so one row expiring while another becomes current redraws the
  list: the expired row shows `unknown (observation_stale)` without `View`.
- The output collector reads at most one byte past the limit and checks the
  limit before appending, so the overflow byte only signals `TooLarge` and is
  never kept; the buffer never holds more than the limit before the child is
  reaped.

At `628fe60b` plus this change, fmt, clippy, the build and 146 cockpit tests
pass.

`cockpit-tmux-adapter` at `628fe60b` (after the switch to std spawn):
P-T4, P-T7, P-T7 restricted, P-T9, P-T14 and P-T8-adapter pass; P-T8 fails
as not proven without the Ghostty comparison, as intended (4 of 5 tests).

## Implementation review round 2 (on `df0e0efe`)

Fixes from the second Sol review (High 1, Medium 2, Low 2) and Opus L2 of
the first round. The High finding repeated the first round's class (a client
started after the commit that unadmit cannot wait for), so the launch path
was simplified instead of patched. All tests and mutations below are **not
run** in the writing session; the orchestrator runs them on the host.

| Finding | Change | Tests | Mutations to run (not run) |
| --- | --- | --- | --- |
| High: Tokio could return a spawn error with a child started; `Unowned` released the flight with the child alive, also for first contact | tmux clients start with std's spawn through `rrx_spawn_hygiene::spawn_std`. std reaps a child whose exec failed before returning the error, so a launch error means no process ran: it is a refusal (`unavailable` for commands, `socket_unavailable` for first contact, which then registers nothing). A launched child is owned by `Owned`, whose collector runs on the blocking pool from the launch: it reads at most the output bound from a non-blocking pipe and waits for the exit, and at the deadline (from the launch) or on stop kills the child first and then waits. `wait` and `stop` return only after that, so a flight ends only after its client has been waited for. An uncollected `Owned` (a panic or a blocking task that never ran) kills and waits on drop. A read failure or the deadline after the launch is unknown and not resent. `Unowned` and the Tokio process path for tmux are removed | `t_spawn_collect_bounds_kills_and_waits`, `t_spawn_stop_returns_after_the_child_is_waited_for`, `t_unknown_launch_error_is_a_refusal_without_resend`, `t_admit_unadmit_between_commit_and_spawn_waits_for_the_child` | Skip the kill at the deadline or on stop; return before the wait; release the flight at the launch; map a launch error to unknown; retry the launch; register after a failed first-contact launch |
| Opus L2: the macOS ACL check ran `/bin/ls` synchronously on async workers without a deadline | `acl_clear` runs `/bin/ls` through the same `Owned` collector with the tmux command deadline and a 4096-byte bound; stdout and stderr share one pipe, so a diagnostic adds a line and refuses. Async callers run the socket check on a blocking thread: admission preparation (a drop guard cancels the reservation if the future is dropped there), the first-contact precheck and post-check, every guarded snapshot, tail and listing (`guarded`), and the listing loop (already). Input preparation stays on the Authority's synchronous path by the #121 contract; it is bounded by the deadline | `t_spawn_merged_reads_both_streams`, `t_sock_refuses_native_acl_with_or_without_an_extended_attribute` (macOS), existing T-ADMIT and T-STALE | Drop the deadline from `acl_clear`; send stderr elsewhere; call the socket check on the async worker in `guarded` |
| Medium: a TTL-expired inference and View stayed while overview replies were pending or dropped | The page checks the drawn terminal rows every second, independent of overview reads, and redraws them when the number of current rows changes; the click-time TTL check stays. The interval ends with the session | Headed browser check: show `waiting_for_human`, then hold or keep dropping overview replies past the TTL; the row turns `unknown (observation_stale)`, View disappears and an old View click opens nothing | Remove the interval; redraw only on overview replies; drop the click-time check |
| Medium: T-ADMIT did not hold a launched child | A second gate holds the launched child after the spawn returns; unadmit is pending before and after the spawn, for first contact and input. The restart test re-admits with the new adapter, observes the same pane, and checks that the new token resolves and accepts input and the old token is refused | `t_admit_unadmit_between_commit_and_spawn_waits_for_the_child`, `t_admit_restart_with_a_live_admission_sends_nothing` | Release the flight at the launch; share the token key with the restarted adapter |
| Low: a bad first listing looked like an empty server | A failed listing creates the server's observation as failed when none exists; the `tmux_server` row of an admitted server with a failed observation carries `reason: observation_unavailable` | `panefmt_bad_first_listing_marks_the_server_unavailable` | Mark only an existing observation; omit the server-row reason; tail or adopt the forged row |
| Low: T-PROVEN accepted conflicting values beside the pinned ones | `pin_evidence` requires one index row, one section of the id at any heading level (level 3), and each record item exactly once as one code span equal to the pin | `t_proven_pin_index_names_a_matching_record` (conflicting digest, server, commit, a `*` bullet, two code spans, second section, second heading level, second row) | Check items by presence; accept a second section or row |

The fake spawner counts launch attempts and launched clients separately:
a launch error is an attempt with no client. The T-STALE in-flight snapshot
test polls the capture until the client is launched, because its recheck now
runs on a blocking thread first.

## Remaining Opus findings (based on `56935d41`)

| Finding | Change | Host test and mutation |
| --- | --- | --- |
| L1 | Socket identity includes birth time from entry metadata, with nanosecond ctime as the fallback. The same identity is compared in the inventory, both first-contact rechecks and the recheck for guarded listing, capture, tail and input. The filesystem check and connection remain separate | `t_sock_reused_inode_with_different_entry_time_refuses_before_spawn` uses a real socket's metadata and simulates the same inode with a different time. Omit the entry time from equality or use ctime when birth time is available |
| L3 | The same-UID socket accepts confirmation as before. The design records that `y` is an operator prompt. The CLI requires terminal stdin and stderr before printing the warning or reading the answer | `t_admit_requires_terminal_stdin_and_stderr` and the existing warning-before-`y` test. Drop either terminal check |
| tmux client cwd | Both version and server commands start from `/` | `t_tmux_env` checks both requests. Omit `current_dir("/")` |
| Unadmit without an admission | The CLI receives `not_admitted` for a missing or inactive slot, including an earlier declined or completed unadmit. An expired slot still goes through the existing revocation barriers and keeps its reason | `t_unadmit_reports_no_admission` and `t_admit_pane_refusal_keeps_the_generation_and_generation_refusal_expires_it`. Return empty success for a missing or inactive slot, or reset the expired reason on unadmit |
| CLI disconnect during first contact | A confirmed attempt can finish after the private peer disconnects. The overview shows `admitted` if it registered or displays `admission_failed` if it failed, including when the socket disappears | `t_admit_disconnect_leaves_outcome_in_listing` drops the Unix peer while the fake client is held, for a successful registration, an unsupported server version and a socket removed during the query. Cancel the query on disconnect, discard its failure reason, or omit failed attempts whose sockets disappeared |

The Rust 1.91.1 `rustfmt --edition 2024 --check` check on the eight changed
Rust files and `git diff --check` pass on this patch. The Rust build, tests,
mutations and headed Chrome check are **not run** in the writing session.
Run the existing Authority ordering tests along with the focused cases on
the host. In headed Chrome with a qualified fixture, confirm the overview's
admission status and failure reason.

## Qualified pin index

Each row's evidence cell names a record by its id (`` `E-<id>` ``). The
record is a `### E-<id>` section below with the lines
``- Client: `<tmux -V>` ``, ``- Server: `<version>` ``,
``- Restricted input: `<true|false>` ``, ``- Limits digest: `<sha256>` `` and
``- Commit: `<40-hex commit>` `` that match the row. Each pin has one row,
each id one section, and each item one line. The T-PROVEN test refuses a
shipped pin without such a record.

| Client | Server | Restricted input | Limits digest | Evidence |
| --- | --- | --- | --- | --- |
| `tmux 3.8` | `3.8` | `false` | `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23` | `E-tmux-3-8` |

### E-tmux-3-8

- Client: `tmux 3.8`
- Server: `3.8`
- Restricted input: `false`
- Limits digest: `4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23`
- Commit: `a324fcca6601429af703f75d98b6d46d88f1e4ed`

Tool: `/opt/homebrew/bin/tmux`, SHA-256 `dfbb8c547d6df2aafdf3d106bff3480b7e9a751753f9e77da0257897c629998b`. Every condition below ran at the commit above, the measured commit; the change that adds this pin changes only `limits.rs` and records. Runs are in "Host runs for the pin".

| Condition | Result | Record |
| --- | --- | --- |
| B1, B2, P-T1, P-T2, P-T5, P-T6, P-T13 template part | B1, P-T1, P-T5, B2 view, P-T6 and `P-T13-template` pass; P-T2 `0:1` not proven and B2 failed only through it, the version-limited exception of design §18.3 B4 (owner acceptance 2026-11-29, `issue-118.md`) | `cockpit-tmux-qualify`, harness `72d9d8d5504903d92ff8a11735473decd5a1050b430a0ea3457075771f078376` |
| P-T4, P-T7, P-T9, P-T14, P-T13 handed-then-lost part, `P-T8-adapter` | pass (P-T13: 10 control runs, swap control rejected, 1,000 counted runs, 0 not produced) | `cockpit-tmux-adapter`, harness `543a0b36136314e167716e6bbf9ab2532a492243a70786e264b70bbbedc36a1e` |
| `P-T8-visual` | pass (Ghostty 1.4.0, read-only client, four modes `same`) | `cockpit-tmux-visual`, harness `543a0b36136314e167716e6bbf9ab2532a492243a70786e264b70bbbedc36a1e` |

P-T14 passed for server `3.8`, so the same change adds `3.8` to `TMUX_LAST_OUTPUT_PROVEN_VERSIONS` and last activity is shown for it.

### Pin review (`5dda2cb1` to `dd067de0`)

| Round | Reviewer | Result |
| --- | --- | --- |
| 2 (`5dda2cb1`) | Opus, security and contract | Approved. Round 1 M1, L1, L3 and L4 fixed; records and the three logs agree on commit, harness, digest and versions |
| 2 (`5dda2cb1`) | Sol | Medium: a proven client with an unproven fixture server ended without an observed refusal; fixed in `b9283cde` (records `not_proven` and stops). Three Lows fixed in the same commit |
| 3 (`b9283cde`) | Sol | Medium closed; three Lows (operator text, restricted P-T7 row, error text) fixed in `4a043bd3` |
| 4 (`4a043bd3`) | Sol | One Low (`Admit` printed for an unproven client), fixed in `dd067de0` |
| 5 (`dd067de0`) | Sol | One Low (`restart-server` text), deferred to #138 |

Deferred items: #138 (Medium 2, Low 7, Nit 1). Each fix round ran fmt, clippy (`-p rrx --all-targets`) and the 242 cockpit library tests.

Full library run at `a336ca4d` (2026-12-10, macOS, no other heavy job on the machine): `cargo fmt --all` left no change; `cargo clippy --locked -p rrx --all-targets -- -D warnings` passed; `cargo test --locked -p rrx --lib -- --test-threads=4` passed 1,779, failed 0, ignored 39. T-PROVEN mutation (the record's `Limits digest` changed by one character): `cockpit::tmux::tests` failed, so the mutation was caught; the record was restored and the worktree was clean.

## Step A mutations observed at `fe927e56`

2026-11-30, macOS. One mutation at a time in the product part of the file,
the named test run alone with `--exact`, the file restored byte for byte and
the worktree clean afterwards. Every unmutated test passed; all 11 mutations
were detected (the test compiled, ran and failed).

| Mutation | Named test | Result |
| --- | --- | --- |
| A pane refusal also expires the admission | `t_admit_pane_refusal_keeps_the_generation_and_generation_refusal_expires_it` | detected |
| Listing rows accepted without the call marker | `panefmt_rows_need_the_call_marker` | detected |
| Drop only the bad rows and adopt the listing | `panefmt_one_bad_row_makes_the_whole_listing_unavailable` | detected |
| `Registry::commit` ignores the admission phase | `t_admit_unadmit_after_lstat_before_commit_spawns_nothing` | detected |
| Release the flight at the launch, before the child is waited for | `t_admit_unadmit_between_commit_and_spawn_waits_for_the_child` | detected |
| No kill at the deadline or on a failed read | `t_spawn_collect_bounds_kills_and_waits` | detected |
| Socket identity without the entry time | `t_sock_reused_inode_with_different_entry_time_refuses_before_spawn` | detected |
| CLI admits without terminal stdin and stderr | `t_admit_requires_terminal_stdin_and_stderr` | detected |
| `unadmit` of a name without an admission reports success | `t_unadmit_reports_no_admission` | detected |
| The sanitizer passes an OSC introducer | `t_sanitize_terminal_output` | detected |
| tmux clients inherit the environment (no `env_clear`) | `t_tmux_env` | detected |

Not run as a one-line mutation: mapping a launch error to `unknown` (it
needs a different control flow, not a substitution).

## Step B — Ghostty adapter

The adapter enumerates same-UID Ghostty bundle processes without scripting
events. Eligibility counts verified, proven generations. A process whose
executable identifies a plausible candidate but whose metadata or identity
cannot be read consistently is omitted and counted as `unreadable_candidate`.
An initial `EPERM` from the identity read is treated as a foreign process
and excluded before counting. `ESRCH` and unstable identities still count
when the executable identifies a plausible candidate.
If there are only skipped observations, Discover reports
`unreadable_candidate`. A failed libproc inventory reports `unobservable`.
An executable path that libproc cannot read gives no basis for classifying
that PID.

The embedded JXA body goes through a pipe on stdin. The argv contains the
fixed `-l JavaScript -` prefix, a validated PID and the validated terminal ID
for Focus only. A generation change returns the server's `target_stale`
status. The shipped proven-version list is empty. With an unproven version,
the product reaches process detection and returns `unsupported_version`.
Working directories come from each new List reply. Worktree association is
part of #122.

Discover keeps its list when it skips candidates. Focus then returns
`unreadable_candidate` until a Discover succeeds with zero skips. The
Automation preflight runs on a worker with a 45-second wait limit and no
inventory lock held by the waiter. Timeout returns `unavailable`. While a
native query remains stuck, another Focus cannot start a second query and
Discover can still run.

Ghostty target tokens are derived from the authenticated session UUID and a
random seed stored with the terminal in the inventory. Session binding
keeps one bounded inventory and uses the existing session lifecycle. A
replacement session cannot use a token from a session that ended, expired
or was revoked, including by `revoke --all`.

### Host tests and mutations

Run `cargo test --locked -p rrx cockpit::ghostty` and the existing cockpit
tests with `cargo test --locked -p rrx cockpit::`. Run the repository's
`scripts/local-ci.sh` for the macOS and Linux checks on the host. On macOS,
run the tracker status mapping unit test with the following command.

```sh
cargo test --locked -p rrx-process-tracker \
  macos::automation::tests::automation_permission_status_mapping -- --exact
```

For each mutation, change one product condition and run the named test alone
by its full name with `--exact`, for example
`cargo test --locked -p rrx cockpit::ghostty::adapter::tests::t_ghostty_closed_adapter -- --exact`.
Record that the output says `running 1 test`, that the unmutated source
passes and that the mutated source fails in the named test's check. Restore
the source before the next mutation. Build, tests and mutations are **not
run** in this implementation session.

| Condition | Test (`rrx` unless noted) | Mutation to detect |
| --- | --- | --- |
| T-GHOSTTY-CLOSED | `cockpit::ghostty::adapter::tests::t_ghostty_closed_adapter` | Publish an invalid terminal ID, dispatch an unknown browser token, or pass display data in the Focus argv |
| T-GHOSTTY-GEN | `cockpit::ghostty::adapter::tests::t_ghostty_gen_adapter` | Skip either generation read, omit generation from the stored identity, or keep a token across a same-PID relaunch |
| T-GHOSTTY-GEN | `cockpit::ghostty::adapter::tests::t_ghostty_gen_adapter_discards_unstable_list` | Publish List results after a generation change |
| T-GHOSTTY-GEN | `cockpit::ghostty::adapter::tests::t_ghostty_gen_adapter_refuses_unproven_and_ambiguous` | Admit an unproven version or select the first of two proven instances |
| Consent | `cockpit::ghostty::adapter::tests::t_ghostty_consent_only_discover_may_run_without_consent` | Skip the permission preflight for a known token, send a Focus for an unknown token, or require prior consent for Discover |
| Consent status | `macos::automation::tests::automation_permission_status_mapping` (`rrx-process-tracker`) | Map `-1744` to denied or an unknown status to granted |
| L3 | `cockpit::ghostty::adapter::tests::t_ghostty_l3_embedded_scripts_on_stdin` | Put a path or inline source in argv, or change the bytes in the script pipe |
| L3 | `cockpit::ghostty::scripts::tests::t_ghostty_l3_child_reads_the_whole_script_on_stdin` | Give the child `Stdio::null()` in `Invocation::confined`, write part of the script, or build `command()` without `confined` |
| L8 | `cockpit::ghostty::adapter::tests::t_ghostty_l8_skips_unreadable_candidates` | Stop counting at the unreadable candidate, omit its typed reason, or call an unreadable-only scan `not_running` |
| L8 | `cockpit::ghostty::process::tests::t_ghostty_l8_scan_counts_unreadable_candidates` | Drop failed observations in `scan_with` (`observe().ok().flatten().map(Ok)`), skip the identity recheck, or count another user's process |
| Opus L2 | `cockpit::ghostty::process::tests::t_ghostty_scan_omits_eperm_only` | Count initial EPERM or suppress ESRCH or EACCES along with EPERM |
| Opus L5 | `cockpit::ghostty::adapter::tests::t_ghostty_stalled_consent_leaves_discover_available` | Wait indefinitely, hold the inventory lock while waiting, or let a second query start while the first is blocked |
| Opus L6 | `cockpit::server::tests::t_ghostty_http_target_token_belongs_to_the_issuing_session` | Omit the session from token derivation or pass a shared session ID through the routes |
| Opus L7 | `cockpit::ghostty::adapter::tests::t_ghostty_focus_requires_a_complete_discover` | Ignore Discover skips, record them only after a successful List, or omit the check after consent |
| Session limits | `cockpit::server::tests::t_ghostty_discover_and_focus_share_a_per_session_interval` | Bypass the route interval or share it across sessions |
| Wiring | `cockpit::server::tests::t_ghostty_http_discover_lists_and_focus_reaches_the_listed_terminal` | `State::with_terminals` drops the Ghostty adapter, Discover answers with no terminals or no `skipped`, or Focus reaches another terminal |
| Revocation | `cockpit::server::tests::t_ghostty_http_revoked_session_gets_no_terminal_data` | Drop the session recheck after the blocking Discover or Focus, or the check before the Focus child starts |
| Qualification | `cockpit::qualify::ghostty::tests::t_ghostty_qualify_verdict_needs_a_closed_interval` | Record `needs_operator` or a positive control before the close, watch and count checks |
| Qualification | `cockpit::qualify::ghostty::tests::t_ghostty_qualify_p_g7_requires_cwd_and_reclassification` | Pass on the cwd transition alone, or pass with the old worktree ID |

### Ghostty real-machine run

Use the dedicated macOS GUI fixture and operator permissions described in
[the #118 procedure](issue-118.md#runs). Run
`/bin/bash scripts/test-outside.sh cockpit-ghostty-qualify` from the clean
candidate commit. The harness now feeds the production stdin invocation and
exercises the production adapter for P-G3 with a test-only version. Record the
commit, OS build, executable and harness hashes, limits, counts and operator
observations. Status for this step is **not proven**.

- P-G3 runs the product adapter: Focus with an unknown token and unset
  consent, the Discover prompt and its denial, Focus with an unknown token
  while denied, Discover and Focus after granting consent, and then Focus
  with the token kept from that Discover after the operator resets consent to
  unset (or, only if a reset is impossible, turns it off). Every Focus returns
  `consent_required` without a prompt except the granted one, which succeeds
  without a prompt. The operator grants consent again before the remaining
  conditions. The record lists each adapter result under `adapter_results`.
  In the operator's run record, note which calling app's entry in System
  Settings → Privacy & Security → Automation received the Ghostty grant.
  The native preflight uses the macOS code in `rrx-process-tracker` inside the
  `rrx` process and the event runs in the child. A consent change between
  the preflight and the child's event, and a preflight attributed to another
  caller than the event, are not exercised; the master design lists them as
  remaining risk.
- With a second OS user running Ghostty and no Ghostty running under the
  cockpit's UID, confirm that Discover reports `not_running` with no skipped
  count. Record the result without user identifiers.
- Observe B3 and P-G1–P-G6 with two synthetic windows, same-version relaunch,
  a second bundle and the stale ID. P-G6 starts with the exact-target positive
  control and then exercises the exited PID, foreign reuse and same-PID Ghostty
  relaunch. Under R5-M3, watch launches, application activation and focus
  throughout each call. These calls run the product invocation through the
  harness runner, not the product adapter. Each `whole_call` record keeps the
  JXA reply (`jxa_reply`), the harness's generation check
  (`generation_check`, `not_run` when that path did not run it) and the
  observations as separate fields. A call whose interval did not close with
  every watch intact, every round trip answered and every count present is
  recorded as `unobservable` and fails B3. Only an observable negative case
  without detected movement is `needs_operator`. A missing fixture, missed
  observation, wrong focus, launch or prompt outside Discover leaves the gate
  unsatisfied. Silence from the observer still requires the operator's
  observation.
- P-G7 asks the operator to `cd` into `cwd-fixture/before` and then into
  `cwd-fixture/after` in the same `rrx-118-a` terminal, keeping its synthetic
  title. These are two linked Git worktrees of a synthetic registered Project.
  After each `ready`, the harness runs product Discover and its association.
  P-G7 passes when the replies refer to the same terminal, both reported
  directories match, and the association shows the expected Project and a
  different worktree identity at the second worktree. The record includes the
  before and after observations using fixture names and IDs. The updated
  P-G7 still needs a headed macOS run.
- On the shipped `rrx cockpit serve` path, verify that Discover with an
  unproven instance shows `unsupported_version` and offers no Focus. Confirm
  the per-session rate-limit and view-session checks in Chrome. On the
  qualified fixture path, verify that the page shows the inferred title and
  current directory, typed messages including Automation guidance, and the
  skipped-candidate count when present. Verify that Focus reports
  `unreadable_candidate` after an incomplete Discover and works after a clean
  Discover. Check Console and Network and capture a synthetic screenshot.
  Browser verification is **not run**.

Keep `GHOSTTY_PROVEN_VERSIONS` empty until the applicable evidence meets B3
and P-G1–P-G7. The headed product-path acceptance is part of #123.

### Step B review round 1 (on `30562fd5`)

Sol found 4 Medium and 6 Low findings; Opus found 7 Low findings and a nit.
The first follow-up handled the Sol findings and Opus L1 and L4 (the same as
Sol M2 and M1). The remaining Opus findings and the consent copy are below.

| Finding | Fix | Test |
| --- | --- | --- |
| Sol M2 / Opus L1: a session revoked during Discover or Focus still got the result | Both routes check the session again after the blocking call and answer `unauthorized` without terminal data. Focus checks the session again just before the child starts (`live` in `Adapter::focus`) | `t_ghostty_http_revoked_session_gets_no_terminal_data` |
| Sol M1 / Opus L4: gap between the consent preflight and the event | Nothing stops a prompt inside the `osascript` event, so the master design lists the gap and a caller mismatch as remaining risk. P-G3 adds Focus with a kept token after consent is reset to unset; the P-G3 text above follows the code | None (real machine, P-G3) |
| Sol M3: P-G7 reported `pass` without the worktree reclassification | This round stopped at `not_proven`. #122 added reclassification to the pass condition. | `t_ghostty_qualify_p_g7_requires_cwd_and_reclassification` (current) |
| Sol M4: the fake read stdin apart from the built command | `Invocation::command` builds through `confined`; a `/bin/cat` child under the same confinement echoes the List and Focus bodies in full | `t_ghostty_l3_child_reads_the_whole_script_on_stdin` |
| Sol Low: P-G6 `product_result` named a harness path | Records `jxa_reply` and `generation_check` (or `not_run`); the product adapter results appear only in P-G3 under `adapter_results` | None (record fields) |
| Sol Low: `needs_operator` before the close checks | The close, watch, round-trip and count checks decide first; a failure records `unobservable` | `t_ghostty_qualify_verdict_needs_a_closed_interval` |
| Sol Low: L8 test injected results past the scan | `scan` reads metadata through `Metadata`; a fake injects an unreadable Info.plist and an unstable identity | `t_ghostty_l8_scan_counts_unreadable_candidates` |
| Sol Low: HTTP tests did not cover the wiring or a successful reply | `State::with_terminals` takes the Ghostty adapter without an `Option`; the test runs Discover and Focus over HTTP through it | `t_ghostty_http_discover_lists_and_focus_reaches_the_listed_terminal` |
| Sol Low: qualification hash lacked the FFI | `macos/automation.rs` is a Ghostty harness hash input | None |
| Sol Low: short names in the mutation procedure | The table above uses full names and asks for `running 1 test` | None |
| Opus L2: foreign processes can inflate the skipped count | Exclude an initial `EPERM` and retain other identity failures for an otherwise plausible candidate | `t_ghostty_scan_omits_eperm_only` and the second-user real-machine check |
| Opus L3 and nit: scope and location of Automation consent | Record the calling app's grant and input scope as residual risk. Point the page to the Ghostty switch in the calling app's Automation entry and record the entry in P-G3 | P-G3 and headed browser verification |
| Opus L5: the permission query has no deadline | Wait on a separate worker for up to 45 seconds without locking the inventory. Return `unavailable` on timeout and keep one query in flight | `t_ghostty_stalled_consent_leaves_discover_available` |
| Opus L6: target tokens are shared between sessions | Bind tokens to the authenticated session without editing the Authority lifecycle or storing an inventory per session | `t_ghostty_http_target_token_belongs_to_the_issuing_session` |
| Opus L7: Focus could use a partial inventory | Preserve the Discover list and refuse Focus with `unreadable_candidate` until a clean successful Discover | `t_ghostty_focus_requires_a_complete_discover` and the HTTP wiring test |

Every new test names the mutations it must catch in its comment and in the
table above. Their mutations, like the rest of the table, are **not run**.
Static checks for the Opus follow-up passed with Rust 1.91.1 `rustfmt --check`
on the seven changed Rust sources, `node --check` on `cockpit.js` and
`git diff --check`.


## Step B mutations observed at `4e862266`

2026-11-30, macOS 27.2.1, Rust 1.91.1. One mutation at a time in the product part
of the file (before `#[cfg(test)]` `mod tests`), then the named test alone with
`cargo test --locked -p <crate> --lib -- --exact <name> --test-threads=1`. Each
file was restored byte for byte and the worktree was clean afterwards. Every
unmutated test passed. All 16 mutations were detected, with no survivors and
no anchor mismatches. Each failure was at the assertion or timeout the test
names for that mutation.

| Mutation | Named test (`rrx` unless noted) | Result |
| --- | --- | --- |
| Drop the session recheck after the blocking Discover | `cockpit::server::tests::t_ghostty_http_revoked_session_gets_no_terminal_data` | Detected (200 instead of 401) |
| Drop the session recheck after the blocking Focus | `cockpit::server::tests::t_ghostty_http_revoked_session_gets_no_terminal_data` | Detected (200 instead of 401) |
| Drop the `live` check just before the Focus child | `cockpit::server::tests::t_ghostty_http_revoked_session_gets_no_terminal_data` | Detected (a fifth child started) |
| Ignore a missing consent before Focus | `cockpit::ghostty::adapter::tests::t_ghostty_consent_only_discover_may_run_without_consent` | Detected |
| Wait for the consent query without a deadline | `cockpit::ghostty::adapter::tests::t_ghostty_stalled_consent_leaves_discover_available` | Detected (guard timeout) |
| Hold the inventory lock during the consent query | `cockpit::ghostty::adapter::tests::t_ghostty_stalled_consent_leaves_discover_available` | Detected (Discover `busy`) |
| Omit the session from the target token | `cockpit::server::tests::t_ghostty_http_target_token_belongs_to_the_issuing_session` | Detected |
| Let Focus through while the last Discover skipped a candidate | `cockpit::ghostty::adapter::tests::t_ghostty_focus_requires_a_complete_discover` | Detected |
| Count an EPERM identity as unreadable | `cockpit::ghostty::process::tests::t_ghostty_scan_omits_eperm_only` | Detected |
| Suppress every identity error (ESRCH, EACCES) like EPERM | `cockpit::ghostty::process::tests::t_ghostty_scan_omits_eperm_only` | Detected |
| Drop the generation recheck after the script | `cockpit::ghostty::adapter::tests::t_ghostty_gen_adapter_discards_unstable_list` | Detected |
| Drop the proven-version check in `select` | `cockpit::ghostty::adapter::tests::t_ghostty_gen_adapter_refuses_unproven_and_ambiguous` | Detected |
| Map `-1744` to denied | `macos::automation::tests::automation_permission_status_mapping` (`rrx-process-tracker`) | Detected |
| Map an unknown status to granted | `macos::automation::tests::automation_permission_status_mapping` (`rrx-process-tracker`) | Detected |
| Record a negative verdict for an unclosed interval | `cockpit::qualify::ghostty::tests::t_ghostty_qualify_verdict_needs_a_closed_interval` | Detected |
| Give the script child `Stdio::null()` in `confined` | `cockpit::ghostty::scripts::tests::t_ghostty_l3_child_reads_the_whole_script_on_stdin` | Detected (empty stdin) |

Not covered by these unit mutations: overriding stdin only inside the
product `command()` (Low 120-B-L1), the `serve` entry wiring (120-B-L2), and
caller regressions of the qualification verdict (120-B-L3). The real-machine
Ghostty run stays **not proven**.
