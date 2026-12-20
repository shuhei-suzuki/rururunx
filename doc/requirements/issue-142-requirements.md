# #142 cockpit: show a terminal card's last activity as a local time

## Purpose

A tmux terminal card shows `last_activity` as the raw number that tmux reports
for `#{pane_last_output_time}` (seconds since the Unix epoch), for example
`1798000000 (inferred · pane_last_output_time · <observed time>)`. An operator
cannot read it without converting it. The #123 acceptance recorded this as a
follow-up (`doc/verification/issue-123.md`, Observations for follow-up).

## Scope

- The `last_activity` line of a tmux terminal card in the overview page
  (`crates/rrx/src/cockpit/assets/cockpit.js`).

## Out of scope

- `elapsed_seconds` (a duration, not a point in time). It keeps its current
  display.
- Ghostty rows. Their `last_activity` stays `unavailable`.
- The overview JSON, rrxd and the tmux observation. The value, its unit and
  its source fields do not change.
- The Project name on terminal cards (#143).

## Acceptance criteria

- AC1: when `last_activity` has a value, the card shows it as a local date and
  time, formatted the same way as the card's `observed at` times (the
  browser's `toLocaleString`).
- AC2: the source label stays as it is now: the source kind, the rule ID
  (`pane_last_output_time`) and the observation time
  (`(inferred · pane_last_output_time · <local time>)`).
- AC3: a value the page cannot turn into a valid date (not a non-negative safe
  integer, or past the largest JavaScript date) is shown as the raw number, not
  as `Invalid Date` or a wrong date.
- AC4: `unavailable`, `unknown` and stale `last_activity` look the same as now.
  So do every other field on the card and the Ghostty rows.
- AC5: the change is checked in a headed browser on a real tmux pane. Both
  times on the line (last activity and observed at) must be readable local
  times.

## Constraints

- The page has no inline script or style, and builds text only with text nodes
  (`el`). The change keeps both.
- No new dependency or asset.
