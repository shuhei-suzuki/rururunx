# #142 design: show a terminal card's last activity as a local time

Requirements: `doc/requirements/issue-142-requirements.md`.

## Current behaviour

- rrxd sends a tmux pane's `last_activity` as
  `Source<u64>` (`crates/rrx/src/cockpit/assoc/state.rs`, `last_activity`):
  `{is: "inferred", value: <#{pane_last_output_time}>, rule_id:
  "pane_last_output_time", observed_at_ms}`, or `unavailable` with a reason.
  `#{pane_last_output_time}` is a tmux time: whole seconds since the Unix
  epoch (the same unit `state` compares with `now` in seconds).
- The page builds the card lines in `terminalFields`
  (`crates/rrx/src/cockpit/assets/cockpit.js`). `last_activity` goes through
  `sourceText(item.last_activity)` with the default format `String`, so the
  value is printed as a number.
- `clock(ms)` already turns an epoch time in milliseconds into
  `new Date(ms).toLocaleString()`. It is used for every `observed at` time,
  including the observation time inside the same `last_activity` label.

## Change

1. Add `epochClock(seconds)` next to `clock`:

   ```js
   // The largest time a JavaScript Date holds, in seconds since the epoch.
   const MAX_DATE_SECONDS = 8.64e12;

   // A time in whole seconds since the epoch as a local clock time; any
   // other value as it is.
   function epochClock(seconds) {
     return Number.isSafeInteger(seconds) && seconds >= 0 && seconds <= MAX_DATE_SECONDS
       ? clock(seconds * 1000) : String(seconds);
   }
   ```

   `seconds * 1000` is at most `8.64e15`, below `Number.MAX_SAFE_INTEGER`, so
   the product is exact and `new Date` of it is valid (AC1, AC3). A value
   above `2^53` has already lost precision in `JSON.parse`, and is not a safe
   integer, so it is shown as the raw number (AC3).

2. In `terminalFields`, pass the formatter only for `last_activity`, keeping
   the field order (`agent`, `state`, `last_activity`, `elapsed_seconds`):

   ```js
   ...["agent", "state"].map((name) => [name, sourceText(item[name])]),
   ["last_activity", sourceText(item.last_activity, epochClock)],
   ["elapsed_seconds", sourceText(item.elapsed_seconds)],
   ```

   `sourceText` applies `format` only to the value (`runtime`,
   `operator_confirmed`, `inferred`, ambiguous candidates), never to the
   source kind, rule ID, observation time or reason. So the label stays
   `(inferred · pane_last_output_time · <local observed time>)` (AC2), and
   `unavailable` / `unknown` lines are unchanged (AC4).

Rejected:

- Formatting in rrxd (sending a string). It would change the overview
  contract and its approved key paths (`browser.rs`,
  `approved_overview_paths`) for a display-only change.
- A relative time ("5m ago"). The page avoids relative times because a poll
  discarded by a revision change does not re-render, so they freeze (the
  comment on `observed`).
- Showing both the local time and the raw number. The raw number is still in
  the overview JSON for anyone who needs it; the card is for reading.

## Impact analysis

| Changed | Consumers (grep) | Effect |
| --- | --- | --- |
| New `epochClock`, `MAX_DATE_SECONDS` in `cockpit.js` | Only `terminalFields` | New names, no shadowing (`grep -n 'epochClock\|MAX_DATE_SECONDS'` is empty before the change) |
| `terminalFields` (`cockpit.js:930`) | Its only caller renders tmux pane cards; `kind == "tmux_server"` returns earlier and has no `last_activity` | Only the `last_activity` value text changes |
| `last_activity` in the stale replacement (`cockpit.js:1144`, `unavailable`) | Rendered through `terminalFields` | Unchanged text (`unavailable (observation_stale)`) |
| Ghostty rows (`cockpit.js:2200`) | Print the constant `unavailable` | Not touched |
| `clock` | Many callers | Not changed |
| Overview JSON, `approved_overview_paths` (`browser.rs:714`) | Contract tests | Not changed: the page only formats differently |
| Source-shape tests in `browser.rs` (`t_render_app_assets_have_no_markup_or_code_sinks`, identifier and member checks) | Scan `cockpit.js` | The new code uses no sink, no computed member and no new global; they must still pass |

Security: the value is formatted into text and inserted with `el` (text node),
as before. No new sink, input or network path.

Master design: `doc/design/master/architecture.md`, the paragraph on terminal
states and their labels, gains one sentence on how the page shows last
activity.

## Tests

The project has no JavaScript runtime in its test stack; `browser.rs` checks
the app source by shape and the real page is checked by hand in a headed
browser.

- `browser.rs`: one test that the `terminalFields` body passes `epochClock` to
  the `last_activity` line, and that `epochClock` guards with
  `Number.isSafeInteger` and the `MAX_DATE_SECONDS` bound before calling
  `clock(seconds * 1000)`. Mutations: drop the formatter from the wiring; drop
  the safe-integer guard; drop the bound. Each must fail the test.
- Local check of the formatter's behaviour (recorded in
  `doc/verification/issue-142.md`): load `clock` and `epochClock` from the
  source in Node and check a normal value, 0, the bound, bound + 1, a negative
  value, a fraction, `2^53`, a string and `null`.
- Headed browser (AC5) with `scripts/test-outside.sh cockpit-accept`: open the
  overview, check that pane A's `last_activity` is a local date and time close
  to the pane's last output, with its unchanged label; screenshot.
- `scripts/local-ci.sh` before push.
