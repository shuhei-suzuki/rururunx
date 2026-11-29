# Issue 121 verification record

Design and mutations are in `doc/design/issue-117-cockpit-design.md` §18.
The carried conditions are R5-H2, R5-M9 and R5-M10 in
`doc/verification/issue-117.md`.

## Step A tests

| Condition | Test and property |
| --- | --- |
| T-HOST | `t_host_only_canonical_address` checks exact and unique Host, the fixed 421 body and the absence of the build identifier on 421. |
| T-ORIGIN | `t_origin_checks_http_and_upgrade` checks POST, JSON, Origin, Fetch Metadata and the HTTP and WebSocket build identifiers. |
| T-NOCRED | `t_nocred_and_security_headers_on_success_and_refusal` checks the response policy, against expected values written independently of the implementation, and absence of CORS and cookies across route outcomes. |
| T-AUTH | `t_auth_one_atomic_exchange_and_process_local_token` races 32 exchanges and checks process-local tokens. `t_auth_launch_idle_and_absolute_expiration` checks monotonic expiry. `t_auth_websocket_first_message_deadline` checks the first-message deadline with an in-memory transport. `t_auth_session_body_is_an_exact_json_object` refuses an array or an extra field and leaves the launch code unused. |
| T-SEP | `t_sep_view_only_cannot_grant_and_http_has_no_write_route` checks view-only and grantless sessions and the closed routes. `t_sep_websocket_messages_are_exact_json_objects` refuses WebSocket messages as arrays or with unknown fields and leaves the view unchanged. `t_sep_websocket_authentication_is_an_exact_json_object` closes a connection whose first message is an array or has an extra field, without `ready`, and lets the exact object with the same token reach `ready`. |
| Overview | `t_overview_uses_published_snapshot_while_rrxd_is_waiting` checks that a pending discovery does not block or supply the browser response. `t_overview_answers_published_rows_while_a_request_is_held` holds the continuation request: overview returns only published rows, the sweep sends one request, and after the request timeout the page reports `rrxd_unreachable` with unknown statuses. |
| T-NOAUTO | `t_noauto_admission_capture_and_reconnect_never_grant` checks that observation, admission and reconnect confer no input grant. |
| T-COMMIT | `t_commit_record_precedes_spawn_and_revocation_waits` holds the record between commit and spawn. `t_commit_handed_then_lost_and_timeout_are_final_unknown` checks two targets: one client hands over its bytes and loses its pipe, the other never hands them over and times out; it checks the bytes each start received. `t_commit_freshness_busy_and_sequence` checks frame and grant expiry, busy state and monotonic delivery IDs. `t_commit_revocation_cannot_enter_between_final_check_and_spawn` holds a start inside its spawn, polls the revocation future in the test until it waits, and checks that it has not invalidated, so it waits at the start gate; the revocation then waits for the outcome. `t_commit_disconnect_is_recorded_before_the_transport_drops` ends the WebSocket and checks, in a hook that runs when the handler drops the transport, that the disconnect is already recorded: a delivery held before its final check by the gate starts no client, and a started one whose terminal accepts the bytes in that hook resolves `unknown`; nothing is resent. `t_commit_disconnect_after_the_final_check_is_started_and_unknown` records the disconnect inside the spawn, after the final check: the client starts once, stops, and the delivery resolves `unknown`, also after a late acceptance. |
| T-GRANT-RACE | `t_grant_race_replacement_and_late_outcome_are_connection_scoped` covers replacement, disconnect, equal IDs and duplicate completion. `t_grant_race_late_outcome_keeps_a_newer_grant` checks the grant ID comparison of a first outcome. `t_grant_race_ten_thousand_interleavings` checks attribution and no late spawn across 10,000 interleavings. |
| T-FRAME-REVOKE | `t_frame_revoke_aborts_the_marked_write_and_rejects_old_capture` checks the locked frame boundary and waits on the write mark. `t_frame_revoke_identity_change_waits_for_the_marked_write` holds a marked frame write in the production handler, lets the fake terminal report another pane identity, and checks that the capture comparison ends the view, that a revocation stays pending while the mark is held, and that the frame is never written. |
| Pre-auth deadline | `t_limits_preauth_deadline_bounds_http_authentication` and `t_limits_preauth_deadline_bounds_websocket_authentication` use paused time: a valid token 1 ms before the deadline authenticates, and at the deadline it fails both when the request (or first message) is processed before the deadline timer and when the timer runs first. `t_limits_preauth_close_does_not_wait_past_the_deadline` stalls the close of a refused and of an oversized first message, received one second before the deadline, and checks that the handler ends at the deadline. |
| T-RETAIN | `t_retain_ring_and_http_errors_do_not_carry_terminal_data_or_secrets` delivers through the fake terminal and checks that the ring entry has only the retained fields, and that records and error bodies carry no synthetic marker or credential. |
| T-BIND-NET | `t_bind_net_exact_loopback_address_and_rrxd_unix_endpoint` checks the address allowlist and the rrxd listener source. |
| R5-M10 | `limits_digest_covers_the_websocket_message_limit` checks that the digest input has `COCKPIT_WS_MESSAGE_BYTES` and that changing only that value changes the digest. |
| Accept recovery | `classifies_transient_and_fatal_accept_errors` checks which errors end the listener and which retries back off. |
| Revoke all | `t_revoke_all_cancels_a_pending_open` exercises the private CLI socket and checks that the prior code can no longer be exchanged and the waiting `open` receives `expired`. |
| Ghostty interval | `t_ghostty_discover_and_focus_share_a_per_session_interval` checks that a second call in either order returns `rate_limited` before the backend is reached, that another session can call independently, and that the interval reopens. |
| `cockpit-serve` | `t_host_origin_and_bind_net_over_tcp` checks the production listener, Host, Origin and subprotocol. `t_auth_query_ignored_over_tcp` checks the source of WS credentials. `t_limits_tcp_preauth_headers_body_and_fragmented_websocket` checks the limits on live connections, including a chunked body that passes the body limit with actual bytes. `t_limits_tcp_responses_without_a_token_close_the_connection` checks that 200, 421, 404, 405, 403 and 401 responses close their connection, also on an authenticated connection. `t_limits_tcp_other_sites_cannot_hold_the_preauth_budget` fills the unauthenticated budget with 16 other-site connections and two page loads while a user view waits for its first message: a new view and the waiting view both reach `ready`. `t_limits_tcp_preauth_deadline_counts_from_accept` checks the close at the deadline for a silent connection, a partial head and a WebSocket upgraded one second before it, and a request completed before it. `t_nocred_tcp_parser_errors_have_the_policy_or_no_response` sends requests the HTTP parser refuses. `t_frame_revoke_tcp_discards_the_incomplete_websocket_message` stops a TCP frame write after the locked re-check, before the first write and during a partial write, and checks that the invalidation ends it before the send timeout. `t_retain_local_socket_round_trip_leaves_no_session_data_on_disk` exercises the private CLI socket and checks disk retention. |

## Step B: browser page

### Assets

`GET /` and the closed list below need no token. Each passes the Host check
first, carries the common response policy and closes its connection, like
every reply to a request without a valid view token. Any other path under
`/assets/` is `404`, and another method on a listed path is `405`.

| Path | Type | Source |
| --- | --- | --- |
| `/` | `text/html; charset=utf-8` | `assets/index.html`, with the build identifier in `<meta name="rrx-build">` |
| `/assets/cockpit.js` | `text/javascript; charset=utf-8` | app |
| `/assets/cockpit.css` | `text/css; charset=utf-8` | app |
| `/assets/vendor/xterm-5.5.0/xterm.js` | `text/javascript; charset=utf-8` | vendored |
| `/assets/vendor/xterm-5.5.0/xterm.css` | `text/css; charset=utf-8` | vendored |
| `/assets/vendor/xterm-5.5.0/LICENSE` | `text/plain; charset=utf-8` | vendored (MIT notice) |

### Vendored xterm.js

Files of the npm package `@xterm/xterm` 5.5.0 (tarball SHA-1
`275fb8f6e14afa6e8a0c05d4ebc94523ff775396`), unchanged, no addons:

| File | From | SHA-256 |
| --- | --- | --- |
| `assets/vendor/xterm-5.5.0/xterm.js` | `package/lib/xterm.js` | `1f991ac3b4b283ebf96e60ae23a00a52765dd3a2e46fa6fdda9f1aab032f7495` |
| `assets/vendor/xterm-5.5.0/xterm.css` | `package/css/xterm.css` | `ba8e6985669488981ccf40c0cefe3aba80722cb6c92de7ad628b0bd717faf2b6` |
| `assets/vendor/xterm-5.5.0/LICENSE` | `package/LICENSE` | `b569f629d00f2626a8100df2a1798210535621e42164dfd426a6fe5aac7b0ccd` |

The two first digests are checked by
`t_render_vendored_xterm_matches_the_recorded_digests`; the LICENSE digest was
computed with `shasum -a 256` when this record was written.

### xterm.js under the unchanged CSP

The CSP (`style-src 'self'`, `script-src 'self'`) is unchanged. The xterm.js
5.5.0 DOM renderer needs three things the policy does not allow, and the page
supplies each without inline style:

- It writes its theme and cell-size rules into two `<style>` elements, which
  the policy does not apply. `cockpit.css` carries the same rules for the fixed
  options of `cockpit.js` (font family, font size, default colours, cursor,
  selection, row spans). Chrome reports the refused `<style>` elements in the
  console when a terminal opens and when it resizes; these reports are
  expected.
- Its 256 palette classes (`xterm-fg-N`, `xterm-bg-N`, dim variants) are in
  that refused theme element. `cockpit.js` builds them from numbers only into a
  constructed stylesheet (`CSSStyleSheet.insertRule`,
  `document.adoptedStyleSheets`). CSSOM rules are not inline style; whether
  Chrome applies them under this CSP is to be confirmed in headed Chrome.
- It applies a direct (24-bit) SGR colour with `setAttribute("style")`, which
  the policy refuses. `cockpit.js` rewrites `38;2`, `48;2` and `58;2` SGR
  parameters to the nearest palette colour (`38;5;N` …) before writing a
  frame, so xterm.js uses a class. The vendored file has no other
  `setAttribute("style")`, no `eval` and no `new Function`; the minimum
  contrast option, which would also set inline style, stays at 1.

### Page behaviour

- The launch code is read from the fragment, the fragment is removed with
  `history.replaceState` before the exchange, and the code is not kept. The
  view token is held in memory only (no `localStorage`, `sessionStorage`,
  IndexedDB or cookies; the design's `sessionStorage` is not used). It is
  forgotten on `pagehide` (which also sends `/api/session/end` with
  `keepalive`), on logout, and on any `401` or `reload_required`.
- The overview polls `POST /api/overview` every 2 s (10 s while hidden), reads
  all pages of one snapshot, and starts again when a later page begins with the
  Projects scope (the snapshot changed). It groups Tasks by Project and by the
  worktree their location names; several Tasks naming one worktree are listed
  together with an `ambiguous` note. Agent, model and PR show `unavailable`.
  Status, reason and observation age come from the page; banners
  `rrxd_absent`, `rrxd_unavailable` and `rrxd_unreachable` and per-scope
  issues are shown as text. "Read first" sets `focus_project`.
- Terminal entries are listed when the overview carries `kind: "terminal"`
  items with a 64-hex `target_token`; the current backend lists none, and the
  page says so. The display fields read from such an item are a provisional
  contract to be fixed with the tmux adapter.
- A pane view opens `/ws/pane?target_token=…` with the subprotocol
  `rrx-cockpit.<build>` and sends `{type:"auth", token}` first. Frames are drawn
  with xterm.js (`disableStdin`, no scrollback, no link handling). The page
  removes again anything other than printable text, `\n` and SGR before
  drawing. `cursor` is read as `[column, row]`, zero-based.
- Input: the grant button is enabled only for an input-eligible session with a
  drawn frame and no delivery in flight. It opens a dialog that shows the
  target; only a trusted click on its confirm button sends `grant_request`.
  The input box is enabled only with a grant. Trusted `keydown`, `paste` (a
  line break needs a confirmation) and `compositionend` events become bytes;
  one delivery is in flight at a time, with `seen_frame_id` of the drawn frame;
  bytes typed meanwhile wait in memory, tagged with their grant, up to
  `pending_input_bytes`, and further bytes are refused with a visible count.
  A grant change, a refusal that ends the grant, an `unknown` outcome,
  `revoked` and the close drop waiting bytes and show the count. Outcomes are
  listed as "arrived", "unknown: may still arrive" or "refused (…)".
- R5-M9: each view has a generation. `revoked`, the close, logout, `pagehide`
  and opening another view bump it, cancel the scheduled render, drop the one
  queued frame and dispose the xterm.js instance with its unparsed writes, and
  clear the screen. A frame is drawn only if its generation is still current
  immediately before drawing, so no frame received before the end is drawn
  after it, however many were queued. Messages of an ended connection are
  ignored.
- Ghostty: Discover and Focus show the typed result as text, including
  `terminal_disabled` and HTTP 429 `rate_limited`.
- Every external string is inserted with `textContent` through `visible`,
  which shows C0, DEL and C1 characters as `\xNN`; HTML is shown as text.

### Step B tests

| Condition | Test and property |
| --- | --- |
| Assets | `t_assets_closed_list_with_fixed_types_after_the_host_check`: every served asset is in an approved list with its approved type, has the response policy and the build identifier, closes the connection and returns the embedded bytes; POST is `405`; a wrong Host is `421` with the fixed body; the required assets are served; prefixes, case variants, dot segments, maps and other files under `/assets/` are `404`. |
| T-RENDER | `t_render_index_names_the_build_and_loads_only_listed_assets`: the page names the build, has no inline script, style or event attribute, and every `src`/`href` is a served asset. `t_render_app_assets_have_no_markup_or_code_sinks`: the app assets use no HTML sink, `eval`, `Function`, `setAttribute`, browser storage, `document.write`, string timers, `@import` or `url(`; every `textContent` assignment goes through `visible`, which escapes C0, DEL and C1. `t_render_vendored_xterm_matches_the_recorded_digests`: the vendored and served xterm.js and xterm.css match the recorded SHA-256. |
| T-PRIVATE-BROWSER | `t_private_browser_http_credentials_only_in_their_carrying_messages`: with a running sweep against an absent rrxd, the session response carries the token and not the code; overview pages (also with the token as cursor), refusals, Ghostty replies, a second exchange, logout and the post-logout `401` carry neither; overview keys are `banner`, `items`, `next`. `t_private_browser_websocket_messages_carry_no_credentials`: through the production WebSocket handler, `ready`, frames, `grant`, `refused`, `delivery`, `revoked` and the delivery ring carry neither credential, and each message's fields stay within an approved list per type. |

### Step B mutations (named, not yet run)

| Mutation | Test expected to fail |
| --- | --- |
| Serve any path under `/assets/` by prefix | `t_assets_closed_list_with_fixed_types_after_the_host_check` |
| Serve an asset as `text/plain` or without a type | `t_assets_closed_list_with_fixed_types_after_the_host_check` |
| Route `/assets/` before the Host check | `t_assets_closed_list_with_fixed_types_after_the_host_check` |
| Keep the connection of an asset reply (`(reply, true)`) | `t_assets_closed_list_with_fixed_types_after_the_host_check` |
| Serve `index.html` without replacing the build placeholder | `t_render_index_names_the_build_and_loads_only_listed_assets` |
| Add an inline `<script>` or an `onclick` attribute to `index.html` | `t_render_index_names_the_build_and_loads_only_listed_assets` |
| Render a title with an HTML sink in `cockpit.js` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Assign `textContent` without `visible` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Keep the token in `sessionStorage` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Change one byte of the vendored xterm.js | `t_render_vendored_xterm_matches_the_recorded_digests` |
| Echo the overview cursor into the page | `t_private_browser_http_credentials_only_in_their_carrying_messages` |
| Return the launch code in the session response | `t_private_browser_http_credentials_only_in_their_carrying_messages` |
| Add the token to `ready`, or a field to frames | `t_private_browser_websocket_messages_carry_no_credentials` |

The page's runtime behaviour (R5-M9, input, the CSP points above) has no
in-process test; it is checked in headed Chrome.

## Mutations

| Mutation | Test expected to fail |
| --- | --- |
| Do not close the connection of a response without a valid token | `t_limits_tcp_responses_without_a_token_close_the_connection`, `t_limits_tcp_other_sites_cannot_hold_the_preauth_budget` |
| Remove the deadline counted from the accept | `t_limits_tcp_preauth_deadline_counts_from_accept` |
| Refuse a new connection when the budget is full, or evict regardless of the Origin shown | `t_limits_tcp_other_sites_cannot_hold_the_preauth_budget` |
| Pass the parser's own responses through the writer | `t_nocred_tcp_parser_errors_have_the_policy_or_no_response` |
| Mark the disconnect only in `close_view` | `t_commit_disconnect_is_recorded_before_the_transport_drops` |
| Record the disconnect after the transport drops (after the `select!` of `ws::run`) | `t_commit_disconnect_is_recorded_before_the_transport_drops` |
| Let a disconnect after the final check cancel the spawn, or report the outcome of a client started before it | `t_commit_disconnect_after_the_final_check_is_started_and_unknown` |
| Remove the invalidation branch of the frame write | `t_frame_revoke_tcp_discards_the_incomplete_websocket_message` |
| Release the start gate before the spawn, or let revocation invalidate without the gate | `t_commit_revocation_cannot_enter_between_final_check_and_spawn` |
| Leave the budget in `ConnectionBudget::authenticated` without comparing the time with the deadline | `t_limits_preauth_deadline_bounds_http_authentication`, `t_limits_preauth_deadline_bounds_websocket_authentication` |
| Send the refusal or size close of an unauthenticated WebSocket with only the send timeout | `t_limits_preauth_close_does_not_wait_past_the_deadline` |
| Decode the first WebSocket message without the object check, or ignore its unknown fields | `t_sep_websocket_authentication_is_an_exact_json_object` |
| Compare a capture without its pane identity | `t_frame_revoke_identity_change_waits_for_the_marked_write` |
| Complete an invalidation without waiting for the write mark | `t_frame_revoke_identity_change_waits_for_the_marked_write`, `t_frame_revoke_aborts_the_marked_write_and_rejects_old_capture` |
| Skip the grant ID comparison of a first outcome | `t_grant_race_late_outcome_keeps_a_newer_grant` |
| Drop `COCKPIT_WS_MESSAGE_BYTES` from the digest input | `limits_digest_covers_the_websocket_message_limit` |
| Decode JSON bodies or WebSocket messages without the object check, or make `revoke` a unit variant | `t_auth_session_body_is_an_exact_json_object`, `t_sep_websocket_messages_are_exact_json_objects` |
| Keep the delivered bytes in a ring entry | `t_retain_ring_and_http_errors_do_not_carry_terminal_data_or_secrets` |
| Answer overview only after the rrxd request ends | `t_overview_answers_published_rows_while_a_request_is_held` |
| Classify a transient accept error as fatal, classify a fatal error as retryable, or assign a zero delay to resource exhaustion | `classifies_transient_and_fatal_accept_errors` |
| Include `X-Rrx-Build` in a 421 response | `t_host_only_canonical_address` |
| Leave unexchanged launch codes in the table during `revoke --all` | `t_revoke_all_cancels_a_pending_open` |
| Bypass the interval in either Ghostty route, call the backend before checking it, track the interval globally or per route, or restart it on refusal | `t_ghostty_discover_and_focus_share_a_per_session_interval` |

Observed at `1c5ca16d` (2026-11-29, macOS, one mutation at a time, each
named test run alone with `--exact`, files restored byte for byte, worktree
clean afterwards). Every unmutated test passed. 19 of the 20 mutations were
detected (the named test compiled, ran and failed); one survived.

| Mutation | Named test | Result |
| --- | --- | --- |
| Keep the connection of a response without a valid token | `t_limits_tcp_responses_without_a_token_close_the_connection` | detected |
| Wait forever instead of the deadline from the accept | `t_limits_tcp_preauth_deadline_counts_from_accept` | detected |
| Evict the oldest connection regardless of the Origin shown | `t_limits_tcp_other_sites_cannot_hold_the_preauth_budget` | detected |
| Refuse the new connection when the budget is full | `t_limits_tcp_other_sites_cannot_hold_the_preauth_budget` | detected |
| Write response heads without the policy | `t_nocred_tcp_parser_errors_have_the_policy_or_no_response` | detected |
| Record the disconnect only after the transport is dropped | `t_commit_disconnect_is_recorded_before_the_transport_drops` | detected |
| Authenticate past the deadline (HTTP) | `t_limits_preauth_deadline_bounds_http_authentication` | detected |
| Authenticate past the deadline (WebSocket) | `t_limits_preauth_deadline_bounds_websocket_authentication` | detected |
| Let a pre-auth close wait only on the send timeout | `t_limits_preauth_close_does_not_wait_past_the_deadline` | detected |
| Include `X-Rrx-Build` in a 421 response | `t_host_only_canonical_address` | detected |
| Leave unexchanged launch codes in place on `revoke --all` | `t_revoke_all_cancels_a_pending_open` | detected |
| Call the Ghostty discover backend without the interval check | `t_ghostty_discover_and_focus_share_a_per_session_interval` | detected |
| Classify `ECONNABORTED` as fatal | `classifies_transient_and_fatal_accept_errors` | detected |
| Revert the TCP listener to `accepted?` (no `recover`) | `t_host_origin_and_bind_net_over_tcp` | **survived**: no test reaches a failing `accept`; the wiring of `recover` is untested (follow-up issue) |
| Remove the invalidation branch of the frame write | `t_frame_revoke_tcp_discards_the_incomplete_websocket_message` | detected |
| Release the start gate before the spawn | `t_commit_revocation_cannot_enter_between_final_check_and_spawn` | detected |
| Skip the grant ID comparison of a first outcome | `t_grant_race_late_outcome_keeps_a_newer_grant` | detected |
| Drop `COCKPIT_WS_MESSAGE_BYTES` from the digest input | `limits_digest_covers_the_websocket_message_limit` | detected |
| Decode HTTP bodies without the object check | `t_auth_session_body_is_an_exact_json_object` | detected |
| Answer overview only after the rrxd request ends | `t_overview_answers_published_rows_while_a_request_is_held` | detected |

Not run as one-line mutations: the WebSocket object check (first and later
messages), the unit `revoke` variant, the capture identity comparison, and
keeping delivered bytes in a ring entry.

## Delivery commit point

A delivery is committed to start at its final check, which holds the start
gate and is followed by the spawn under the same gate. A disconnect is not a
cancellation and does not take the gate. When the disconnect is recorded
before the final check, the start refuses and no client starts. When it is
recorded after the final check, the delivery counts as started: its client
stops, the delivery resolves `unknown`, and it is not resent. The handler
records the disconnect as soon as its reading or writing side ends, before it
drops the transport, so an outcome that arrives once the peer can see the end
resolves `unknown` rather than `accepted_by_tmux`. Revocation, which takes the
input authority away, keeps its order through the gate.

## Pre-auth deadline

`ConnectionBudget::authenticated` succeeds only while the current time is
before the deadline counted from the accept. The time is read under the same
pool lock that removes the entry, so waiting for that lock cannot carry an
earlier check past the deadline. Past it the entry stays in the budget, so the
deadline timer still ends the connection, and the result does not depend on
whether the request or the timer is processed first. HTTP and WebSocket
requests authenticate through `State::authenticate_admitted`: the token is
found live, the slot is left, and only then does the session's idle clock
move, so a request refused by its deadline or eviction does not extend the
session (`t_auth_refused_admission_does_not_extend_the_session`). At
`543df91e` plus this change, fmt, clippy, the build, 88 cockpit tests and the
10 `cockpit-serve` tests pass. Mutations checked on it: removing the deadline
from the locked removal (detected by both deadline tests) and ignoring the
admission result (detected by the idle test). The close
frame of a refused or oversized first WebSocket message is attempted, but its
send ends at that deadline or an eviction.

## `cockpit-serve` selection

§18.2 of the frozen design names `cargo test … -- --ignored`. The entry
instead selects the listed tests by exact name, as `rrxd-endpoint` does, and the
tests are not ignored: the host `cargo test` in `scripts/local-ci.sh` runs no
ignored tests, and ignoring them would leave the listener tests out of the host
run. The entry fails when `cargo test` fails, when any listed test is missing
from the log, or when the passed count differs from the list.

## Session idle expiry

The frozen design §9.3 specifies idle and absolute expiry. It leaves the
operations that reset the idle timer unspecified. The implementation measures
idle time from session creation or the last live-session touch. Token
authentication, opening a pane view and handling a grant request or input
commit can touch the session. Passive receipt of frames, visibility messages
and WebSocket pings do not, so a tab that only displays frames can expire
after 30 minutes. The 12-hour absolute deadline still applies.

The browser protocol has no dedicated expiration refusal. The periodic expiry
sweep invalidates pane views with `revoked`. If a capture checks the session
after the deadline and before the sweep removes it, the view can end with
`unauthorized`. The local CLI's `expired` reply applies to pending launch
codes. The existing `t_auth_launch_idle_and_absolute_expiration` checks the
monotonic session deadlines.

## Residual risks

- Another process of the same OS user can send the canonical Origin and so
  hold the unauthenticated budget with connections that are not displaced.
- A page that opens new connections faster than the listener reads a request
  can displace a new user connection before its first request arrives.

## Results

| Command or condition | SHA | Count | Result |
| --- | --- | --- | --- |
| `cargo fmt --all -- --check` | `1c5ca16d` | | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | `1c5ca16d` | | pass |
| `cargo build --locked -p rrx --bins` | `1c5ca16d` | | pass |
| `cargo test --locked -p rrx --lib cockpit::` (subset, not the workspace run) | `1c5ca16d` | 87 | pass |
| `cargo test --locked --workspace --no-fail-fast` | | | not run yet (part of `scripts/local-ci.sh`) |
| `/bin/bash scripts/test-outside.sh cockpit-serve` | `1c5ca16d` | 10 | pass |
| `scripts/local-ci.sh` | | | |
| Step B tests (`cargo test --locked -p rrx --lib cockpit::server::tests::browser`) | | | not run yet |
| Step B page in headed Chrome (overview, empty terminals, Ghostty states, CSP console) | | | not run yet |
| P-C1 and P-C2, headed Chrome | | | |
