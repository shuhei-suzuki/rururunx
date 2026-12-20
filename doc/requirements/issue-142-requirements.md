# #142 cockpit: show a terminal card's last activity as a local time

## Purpose

A tmux terminal card shows `last_activity` as the raw number that tmux reports
for `#{pane_last_output_time}` (seconds since the Unix epoch), for example
`1798000000 (inferred · pane_last_output_time · <observed time>)`. An operator
cannot read it without converting it. The #123 acceptance recorded this as a
follow-up (`doc/verification/issue-123.md`, Observations for follow-up).

## Scope

The `last_activity` value of a tmux pane, wherever the page shows the pane's
fields (`crates/rrx/src/cockpit/assets/cockpit.js`). The page builds them once
per row in `terminalFields` and shows the same list in three places:

- the terminal card in the overview;
- the header of an open pane view (`Target … name=value …`);
- the input grant dialog, which lists the pane's fields so the operator can
  check the target before granting input.

## Out of scope

- `elapsed_seconds` (a duration, not a point in time). It keeps its current
  display.
- Ghostty rows. Their `last_activity` stays `unavailable`.
- The overview JSON, the cockpit's tmux observation and rrxd. The value, its
  type and unit, and its source fields do not change.
- The Project name on terminal cards (#143).

## Acceptance criteria

- AC1: when `last_activity` has a value, the page shows it as a local date and
  time, formatted the same way as the card's `observed at` times (the
  browser's `toLocaleString`), in all three places in Scope.
- AC2: the source label stays as it is now: the source kind, the rule ID
  (`pane_last_output_time`) and the observation time
  (`(inferred · pane_last_output_time · <local time>)`).
- AC3: 0 (no output time, not 1970) and a value the page cannot turn into a
  valid date (not a positive safe integer, or past the largest JavaScript
  date) are shown as before: the
  browser's string of the number `JSON.parse` produced, not `Invalid Date` or
  a wrong date. Recovering integers above `2^53` that `JSON.parse` rounded is
  out of scope.
- AC4: `unavailable`, `unknown` and stale (`observation_stale`) `last_activity`
  look the same as now, and so does every other field of the pane, in the same
  order. The Ghostty rows do not change.
- AC5: checked in a headed browser with a qualified tmux (the
  `cockpit-accept` fixture with tmux 3.8, pane admitted):
  1. let the pane stay quiet for a while after its last output;
  2. for one overview reply, compute the expected local times of
     `last_activity.value` (seconds) and `last_activity.observed_at_ms`
     (milliseconds) in the same browser, and check that the card shows each
     of them in its place;
  3. print in the pane and check that the last activity time advances;
  4. check the same line in the open view's header and in the grant dialog
     (open it, read it, cancel), and that the two times on the line are told
     apart by their place (value first, observation time inside the label).
  The record names the SHA, the browser's locale and time zone, and has a
  screenshot of each place.

## Constraints

- The page has no inline script or style, and builds text only with text nodes
  (`el`). The change keeps both.
- No new dependency or asset.
