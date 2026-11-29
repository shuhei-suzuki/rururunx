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
| T-ADMIT | Warning before the interactive answer and no server call before confirmation. Unadmit before first contact prevents spawn; unadmit during contact waits and prevents registration. Later operations recheck the directory and socket and drain commands committed before revocation. A guard refusal expires the admission and restart clears admissions | Move first contact into preparation, remove the locked ticket check or registration check, omit the per-command lstat, or complete unadmit without its flight barrier |
| T-PROVEN | Cross-pair and changed-digest refusals, qualification limits in the digest, restricted input refusal before spawn and a passing ASCII/control frame | Match client and server independently, omit a digest term, or skip the restricted byte check |
| T-UNKNOWN | A lost fake client stops once and yields unknown. Existing Authority tests check that unknown invalidates the originating grant | Report acceptance on a lost client or repeat the spawn |
| T-STALE | Tokens with another pane, generation or key refuse. A proven snapshot that returns after the pane identity changes is dropped | Omit a tested field from the HMAC or accept capture without the final identity recheck |
| T-SANITIZE | A proven fake snapshot and raw control-string fixtures retain text, line breaks and SGR. OSC, device reports, switches and controls are removed | Return raw snapshot contents or accept arbitrary CSI finals or OSC bodies |
| T-INFER | A current visible match is labelled inferred with rule and time. When the prompt scrolls beyond the last non-empty lines the next observation clears it | Preserve the previous match or inspect more than the visible line budget |
| PANEFMT L4 | Tab, newline, malformed target id and invalid flag rows are dropped and a neighbouring valid row survives | Accept surplus fields or remove fixed field grammar checks |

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
| P-T8 | Target screen markers and dimensions in normal, alternate, copy mode and a resized non-active pane. Equal-nonce pane text cannot forge or duplicate the proof. Compare the same modes against a Ghostty tmux client on the host | not run |
| P-T9 | Maximum input frame fits the WebSocket message limit and reaches the recorder byte-exactly with either pin restriction | not run |
| P-T14 | Read the guarded list before and after synthetic visible output and record whether decimal last-output time advances | not run |
| Headed Chrome | On the qualified fixture path, check the authenticated overview, stale listing, view, grant, delivery, revocation and console/network results | not run |

The nonce refusal line carries no failed-term detail. The adapter expires
the admission whenever it receives that line with a successful client exit.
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

## Qualified pin index

| Client | Server | Restricted input | Limits digest | Evidence |
| --- | --- | --- | --- | --- |
