# #142 design: show a terminal card's last activity as a local time

Requirements: `doc/requirements/issue-142-requirements.md`.

## Current behaviour

- The cockpit's tmux adapter observes the panes and adds them to the overview
  reply (`crates/rrx/src/cockpit/server/http.rs`, the terminal rows;
  `crates/rrx/src/cockpit/tmux/observe.rs`, `display`;
  `crates/rrx/src/cockpit/projection.rs`). A pane's `last_activity` is
  `PaneState::last_activity` (`crates/rrx/src/cockpit/assoc/state.rs`), a
  `Source<u64>`:
  - `{is: "inferred", value: <#{pane_last_output_time}>, rule_id:
    "pane_last_output_time", observed_at_ms}` when the observation is fresh
    and the tmux version is in `TMUX_LAST_OUTPUT_PROVEN_VERSIONS`;
  - `unavailable (pane_last_output_time_unproven_or_missing)` when the value
    is missing or the version is not proven;
  - `unavailable (observation_unavailable)` or `(observation_stale)` when the
    observation failed or expired.
  `#{pane_last_output_time}` is a tmux time: whole seconds since the Unix
  epoch (the same unit `state` compares with `now` in seconds).
- The page builds a pane's fields in `terminalFields`
  (`crates/rrx/src/cockpit/assets/cockpit.js`). `last_activity` goes through
  `sourceText(item.last_activity)` with the default format `String`, so the
  value is printed as a number.
- The same field list is shown in three places: the overview card
  (`renderTerminals`), the open view's header (`setPaneFields`, kept as
  `pane.fields`, refreshed with each overview and set by `openPane`) and the
  input grant dialog (lists `pane.fields`).
- On the page, a row whose observation TTL has passed is replaced by
  `currentTerminal`, which sets `last_activity` to
  `unavailable (observation_stale)` before `terminalFields` runs.
- `clock(ms)` already turns an epoch time in milliseconds into
  `new Date(ms).toLocaleString()`. It is used for every `observed at` time,
  including the observation time inside the same `last_activity` label.

## Change

1. Add `epochClock(seconds)` next to `clock`:

   ```js
   // The largest time a JavaScript Date holds, in seconds since the epoch.
   const MAX_DATE_SECONDS = 8.64e12;

   // A time in whole seconds since the epoch as a local clock time; any
   // other value as it is. 0 stays a number: it is no output time, not 1970.
   function epochClock(seconds) {
     return Number.isSafeInteger(seconds) && seconds > 0 && seconds <= MAX_DATE_SECONDS
       ? clock(seconds * 1000) : String(seconds);
   }
   ```

   The cockpit's tmux row parser accepts `0` for `#{pane_last_output_time}`
   (`crates/rrx/src/cockpit/tmux/identity.rs`, `optional_number`), and tmux
   may report 0 for a pane with no output yet (not measured). Shown as a date,
   it would be a plausible but false `1/1/1970`; it stays `0` as today.

   `seconds * 1000` is at most `8.64e15`, below `Number.MAX_SAFE_INTEGER`, so
   the product is exact and `new Date` of it is valid (AC1, AC3). Any other
   value is shown with `String`, as today (AC3). From `2^53` on, not every
   integer is representable: `JSON.parse` has already rounded such a value,
   and the page shows the rounded number, as today. `2^53` itself is not a
   safe integer, so it is shown as a number too.

2. In `terminalFields`, pass the formatter only for `last_activity`, keeping
   the field order (`agent`, `state`, `last_activity`, `elapsed_seconds`):

   ```js
   ...["agent", "state"].map((name) => [name, sourceText(item[name])]),
   ["last_activity", sourceText(item.last_activity, epochClock)],
   ["elapsed_seconds", sourceText(item.elapsed_seconds)],
   ```

   `sourceText` applies `format` only to the value (`runtime`,
   `operator_confirmed`, `inferred`, and the non-null candidates of
   `ambiguous`), never to the source kind, rule ID, observation time or
   reason. So the label stays
   `(inferred · pane_last_output_time · <local observed time>)` (AC2), and
   `unavailable` / `unknown` lines are unchanged (AC4). Because the three
   places share the list, all three show the local time (AC1).

Rejected:

- Formatting in the server (sending a string). It would change the type and
  unit of `last_activity.value` in the overview contract for a display-only
  change.
- A relative time ("5m ago"). The page avoids relative times because a poll
  discarded by a revision change does not re-render, so they freeze (the
  comment on `observed`).
- Showing both the local time and the raw number. The raw number is still in
  the overview JSON for anyone who needs it; the card is for reading.

## Impact analysis

| Changed | Consumers (grep) | Effect |
| --- | --- | --- |
| New `epochClock`, `MAX_DATE_SECONDS` in `cockpit.js` | Only `terminalFields` | New names, no shadowing (`grep -n 'epochClock\|MAX_DATE_SECONDS'` is empty before the change) |
| `terminalFields` | `renderTerminals` (overview card), whose list is also passed to `openPane` and `setPaneFields` (`pane.fields`: open view header) and read by the input grant dialog | Only the `last_activity` value text changes, in all three places; `kind == "tmux_server"` returns earlier and has no `last_activity` |
| `last_activity` in the stale replacement (`currentTerminal`, `unavailable`) | Rendered through `terminalFields` | Unchanged text (`unavailable (observation_stale)`) |
| Ghostty rows (the Discover list) | Print the constant `unavailable` | Not touched |
| `clock` | Many callers | Not changed |
| Overview JSON, `approved_overview_paths` (`browser.rs`) | Contract tests | Not changed: the page only formats differently |
| Source-shape tests in `browser.rs` (`t_render_app_assets_have_no_markup_or_code_sinks`, identifier and member checks) | Scan `cockpit.js` | The new code uses no sink, no computed member and no new global; they must still pass |

Accepted limits (implementation review r1):

- The value and the observation time now share one format on the line. They
  are told apart by place: the value first, the observation time inside the
  label after the rule ID, as AC2 requires. The grant dialog's target is
  `target` and `frame`; `last_activity` is context. AC5 checks how the dialog
  reads.
- A future value (a clock set back) is shown as a future date; before it was
  a number. `state` does not become `active` for it (`checked_sub`).
- In right-to-left locales, `toLocaleString` can insert marks that `visible`
  shows as escapes. This already applies to every `observed at` time and is
  left to a separate Issue.

The pane header joins fields as `name=value` with spaces, so the local time's
own spaces and comma appear inside the header line. It stays readable because
the next field starts with `elapsed_seconds=`; no change to the header format.

Security: the value is formatted into text and inserted with `el` (text node),
as before. No new sink, input or network path.

Master design: `doc/design/master/architecture.md`, the paragraph on terminal
states and their labels, gains one sentence on how the page shows last
activity.

## Tests

The project has no JavaScript runtime in its test stack; `browser.rs` checks
the app source by shape and the real page is checked by hand in a headed
browser.

- `browser.rs`, `terminal_last_activity_is_shown_as_a_local_time`: the
  `terminalFields` body passes `epochClock` to the `last_activity` line and
  renders `last_activity` once (counted in the body as written, so any quote
  kind counts, over the range `code_only` gives, so a brace in a comment or
  literal does not cut it); `epochClock` has
  the safe-integer, positive and bound guards before
  `clock(seconds * 1000)`; the bound is the largest ECMAScript time value in
  seconds. It checks presence only, not how the guards combine (an `||` in
  place of `&&` passes it); the Node checks below catch that. Mutations of
  the Rust test: drop the formatter from the wiring; add `last_activity` back
  to the shared list; drop each guard; let 0 through; change the bound.
- Local Node checks, recorded in `doc/verification/issue-142.md` (scripts in
  the ignored `.rrx/i142/`, not part of the test stack):
  - `epoch-clock-check.mjs`: `epochClock` from the source, for a normal value,
    0, 1, the bound, bound + 1, a negative value, a fraction, `2^53`, a string
    and `null`.
  - `fields-diff.mjs`: `terminalFields` and `currentTerminal` (with
    `sourceText` and their other helpers) loaded from `main` and from the
    working copy, for the same rows: `inferred`, `runtime` and `ambiguous`
    values, `unavailable`, `unknown`, a missing field, a value past the bound,
    the value 0, a stale row, a tmux server row. Every field must be
    identical, in the same order, except a `last_activity` value, which must
    be the old text with the number replaced by its local time (AC2, AC4).
  - `node-mutate.mjs`: mutations of a copy of `cockpit.js` (`||` guard, each
    guard dropped, 0 let through, the bound in milliseconds,
    `clock(seconds)`, the formatter unwired, the formatter on
    `elapsed_seconds`, the format applied to the source kind); each must make
    one of the two checks report a `FAIL` line. A check that stops with an
    error before judging is counted as `ERROR`, not as caught.
- Headed browser (AC5) with `scripts/test-outside.sh cockpit-accept`, steps
  as in AC5.
- `scripts/local-ci.sh` before push.
