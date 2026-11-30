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
| T-SOCK | Reject symlink directories and entries, extra links, unsafe modes, invalid names and a foreign reported bind path. The ACL parser refuses an ACL even when the mode field ends in `@` | Follow symlinks, allow link count above one, ignore the directory mode or ACL, or skip the reported bind path comparison |
| T-ADMIT | Warning before the interactive answer and no server call before confirmation. Unadmit before first contact prevents spawn; unadmit during contact waits and prevents registration. Later operations recheck the directory and socket and drain commands committed before revocation. A fake hook holds `prepare` after its lstat: unadmit there leaves the later commit refused with zero spawns. A hook holds the spawn after the commit: unadmit stays pending until that client ends, first contact does not register, and a committed input still completes. A pane-guard refusal keeps the admission and another pane of the generation accepts input; a generation-guard refusal expires it and later commands spawn nothing. A restart from a live admission resolves no token and sends nothing | Move first contact into preparation, remove the locked ticket check or registration check, omit the per-command lstat, complete unadmit without its flight barrier, expire on a pane refusal, keep the admission after a generation refusal, or share the registry or key with a restarted adapter |
| T-PROVEN | Cross-pair and changed-digest refusals, qualification limits in the digest, restricted input refusal before spawn and a passing ASCII/control frame. Every shipped pin needs an index row whose evidence cell names a record with the same client, server, flag and digest and a commit | Match client and server independently, omit a digest term, skip the restricted byte check, accept an empty evidence cell, a record of another digest or pair, a missing record or one without its commit |
| T-UNKNOWN | A lost fake client stops once and yields unknown. A spawn error after the commit yields unknown for input and a stale snapshot, keeps the admission, leaves no flight and is not resent. Existing Authority tests check that unknown invalidates the originating grant | Report acceptance on a lost client, repeat the spawn, or refuse after a spawn error that follows the commit |
| T-STALE | Tokens with another pane, generation or key refuse. A proven snapshot that returns after the pane identity changes is dropped | Omit a tested field from the HMAC or accept capture without the final identity recheck |
| T-SANITIZE | A proven fake snapshot and raw control-string fixtures retain text, line breaks and SGR. OSC, device reports, switches and controls are removed | Return raw snapshot contents or accept arbitrary CSI finals or OSC bodies |
| T-INFER | A current visible match is labelled inferred with rule and time. When the prompt scrolls beyond the last non-empty lines the next observation clears it | Preserve the previous match or inspect more than the visible line budget |
| PANEFMT | A cwd or title holding a newline followed by a complete row without the call's marker or with another call's marker, a tab inside a value, a malformed target id or an invalid flag makes the whole listing unavailable. The observed row then shows `observation_unavailable` without a token, the admission stays live and the forged pane is never tailed | Accept a row without the call's marker, keep the other rows of such a listing, accept surplus fields or skip the fixed grammar, keep the previous observation, or expire the admission |
| Overview | A terminal list over the budget ends with `terminals_partial` and the omitted count; rows carry `observed_at_ms` and `observation_ttl_ms` | Drop the marker, miscount the omitted entries, or omit the time or TTL |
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
| P-T8 | Target screen markers and dimensions in normal, alternate, copy mode and a resized non-active pane. Equal-nonce pane text cannot forge either refusal line or duplicate the proof. Compare the same modes against a Ghostty tmux client on the host. The test records `P-T8-adapter` and then fails with `not proven` until that comparison exists, so the entry cannot pass on the adapter part alone | not run |
| P-T9 | Maximum input frame fits the WebSocket message limit and reaches the recorder byte-exactly with either pin restriction | not run |
| P-T14 | Read the guarded list before and after synthetic visible output and record whether decimal last-output time advances | not run |
| Headed Chrome | On the qualified fixture path, check the authenticated overview, stale listing, view, grant, delivery, revocation and console/network results | not run |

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
| P-T8 passed without the Ghostty comparison | `p_t8_snapshot_modes_size_and_markers` records `P-T8-adapter` and fails with `not proven` | Outside entry (host) | Return `Ok` or emit `pass` for P-T8 |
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

A spawn error after the commit leaves no handle, so unadmit cannot wait for
a client the OS may have started before the error. The reply stays unknown
and the frame is never resent; such a client is bounded only by tmux itself.

## Qualified pin index

Each row's evidence cell names a record by its id (`` `E-<id>` ``). The
record is a `### E-<id>` section below with the lines
``- Client: `<tmux -V>` ``, ``- Server: `<version>` ``,
``- Restricted input: `<true|false>` ``, ``- Limits digest: `<sha256>` `` and
``- Commit: `<40-hex commit>` `` that match the row. The T-PROVEN test
refuses a shipped pin without such a record.

| Client | Server | Restricted input | Limits digest | Evidence |
| --- | --- | --- | --- | --- |
