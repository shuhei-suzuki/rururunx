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
- The session has a generation. Forgetting the token advances it; every HTTP
  reply (exchange, overview, Ghostty, logout) and the overview timer change
  the page only while the generation they started in is current, and requests
  carry the token their caller started with. A `pagehide` during the exchange
  ends the session the late reply opened, unused.
- Logout retires the session locally at the click (no new view, poll or
  request starts), holds the connected view (screen cleared, no frame drawn,
  input off, socket kept), sends `/api/session/end`, and closes the view only
  after the reply. The deliveries in flight are listed from `revoked` ("at
  revocation") and from the reply ("at logout"); if the request fails the page
  says the deliveries could not be confirmed and may still arrive, naming the
  local delivery in flight.
- The overview polls `POST /api/overview` every 2 s (10 s while hidden) and
  reads up to 64 pages per poll. A snapshot with more pages is continued from
  its cursor by the next poll; the rows read so far are shown as partial. A
  page after a cursor that begins with the Projects scope (the server answers
  a cursor of another revision from its first item) drops the rows read so far
  and starts over from that page, so rows of two revisions are never shown
  together. It groups Tasks by Project and by the worktree their location
  names; several Tasks naming one known worktree are listed together with an
  `ambiguous` note, and Tasks whose worktree is absent, withheld or unknown
  are listed apart by the reason, without that note. Agent, model and PR show
  `unavailable`. Status, reason, observation time (`observed_at_ms`) and age
  come from the page, each row's age counted from the arrival of its page;
  the freshness line shows the read time. Banners `rrxd_absent`,
  `rrxd_unavailable` and `rrxd_unreachable`, per-scope issues, invalid rows
  and withheld reasons of Projects, Goals and Tasks are shown as text. A
  failed read keeps the last page, drawn again with current ages, and says
  when it was read and when the read failed. "Read first" sets
  `focus_project`.
- Terminal entries are listed when the overview carries `kind: "terminal"`
  items with a 64-hex `target_token`; the current backend lists none, and the
  page says so. The display fields read from such an item are a provisional
  contract to be fixed with the tmux adapter.
- A pane view opens `/ws/pane?target_token=…` with the subprotocol
  `rrx-cockpit.<build>` and sends `{type:"auth", token}` first. Frames are drawn
  with xterm.js (`disableStdin`, no scrollback, no-op link activation). The page
  removes again anything other than printable text, `\n` and SGR before
  drawing. `cursor` is read as `[column, row]`, zero-based.
- Input: the grant button is enabled only for an input-eligible session with a
  shown frame and no delivery in flight. It opens a dialog that shows the
  target and focuses Cancel by default. Only a trusted click on its confirm
  button sends `grant_request`.
  Grants have a generation: Revoke, a hold, an ended grant and the end of the
  view advance it, and a `grant` reply is adopted only for a request sent in
  the current one, so a reply that arrives after Revoke and before `revoked`
  leaves the input box disabled. The input box is enabled only with a grant
  on a live view that is not being revoked or held. Trusted `keydown`,
  `paste` and `compositionend` events become bytes. The newline rule in the
  frozen design (§9.5) is extended to require an additional confirmation
  for any pasted C0 control other than tab, DEL or any C1 control. The
  dialog identifies the presence of control characters. One delivery is in
  flight at a time, with `seen_frame_id` of the shown frame. Bytes typed
  meanwhile wait in memory, tagged with their grant, up to
  `pending_input_bytes`, and further bytes are refused with a
  visible count. A grant change, a refusal that ends the grant, an `unknown`
  outcome, `revoked` and the close drop waiting bytes and show the count;
  after a switch to another view the count of the ended view stays in the
  delivery list. Outcomes are listed as "arrived", "unknown: may still
  arrive" or "refused (…)".
- R5-M9: each view has a generation. `revoked`, the close, logout, `pagehide`
  and opening another view bump it, cancel the scheduled render, drop the one
  queued frame and dispose the xterm.js instance with its unparsed writes, and
  clear the screen. A frame is drawn only if its generation is still current
  immediately before drawing, so no frame received before the end is drawn
  after it, however many were queued. A frame counts as shown only in the
  completion callback of its xterm.js write, which also checks the view
  generation and the terminal, so `seen_frame_id` and the grant button never
  run ahead of the screen and a late callback of an ended view changes
  nothing. Messages of an ended connection are ignored.
- Ghostty: Discover and Focus show the typed result as text, including
  `terminal_disabled` and HTTP 429 `rate_limited`.
- Every external string is inserted with `textContent` through `visible`,
  which shows every C0, DEL and C1 character as `\xNN` and every bidi and
  zero-width format character as `\u{NNNN}` (at least four hex digits). HTML
  is shown as text.

Design §18.3 P-C1 still names `sessionStorage`. The page holds the view
token in memory only. Reconcile the P-C1 checks with this behaviour during
the #123 acceptance.

### Step B tests

| Condition | Test and property |
| --- | --- |
| Assets | `t_assets_closed_list_with_fixed_types_after_the_host_check`: every served asset is in an approved list with its approved type, has the response policy and the build identifier, closes the connection and returns the embedded bytes; POST is `405`; a wrong Host is `421` with the fixed body; the required assets are served; prefixes, case variants, dot segments, maps and other files under `/assets/` are `404`. |
| T-RENDER | `t_render_index_names_the_build_and_loads_only_listed_assets`: the page names the build; its tags, parsed with whitespace around `=`, either quote or none and any case, have no `<style>`, frame, object, base or form element, no `style`, `on…`, `srcdoc` or `formaction` attribute, no script without `src` or with a body, and every `src`/`href` is a served asset. `t_render_app_assets_have_no_markup_or_code_sinks`: the app assets use no HTML sink, `innerText`, `eval`, `Function`, `setAttribute`, `Reflect`, `defineProperty`, browser storage, `document.write`, `@import` or `url(`; in `cockpit.js` with comments and literals blanked, no computed member has a literal in its key or is called or assigned (so `el["inner" + "HTML"]` and `document["write"](…)` are found), every `setTimeout`/`setInterval` argument is a function expression, an arrow or the name of a declared function (a name is never accepted by its prefix, so `asyncText` is refused), and every `textContent` assignment goes through `visible`. `t_render_visible_escapes_control_characters_and_keeps_text`: the flags of `CONTROL` are exactly `g`; the body of `visible`, as written with its literals, is `String(value).replace(CONTROL, …)` with the replacement `point <= 0xff ? "\\x" + hex.padStart(2, "0") : "\\u{" + hex.padStart(4, "0") + "}"` of `c.charCodeAt(0).toString(16)`; the code points `CONTROL` matches, read from its pattern, include representative C0, DEL and C1 characters and exclude printable text, and a title with HTML, ANSI, several C0, DEL, C1 and format characters becomes the expected text under that replacement. The tests do not run JavaScript, so the output of `visible` itself is checked in headed Chrome (#123, below). `t_overview_poll_reads_one_whole_snapshot`: `OVERVIEW_PAGES` equals `COCKPIT_SNAPSHOT_BYTES / COCKPIT_OVERVIEW_PAGE_BYTES` rounded up, plus one (129), and `readOverview` starts from a null cursor and assigns no `overview` state. `t_render_vendored_xterm_matches_the_recorded_digests`: the vendored and served xterm.js and xterm.css match the recorded SHA-256. |
| T-PRIVATE-BROWSER | `t_private_browser_http_credentials_only_in_their_carrying_messages`: with a running sweep against an absent rrxd, the session response carries the token and not the code; overview pages (also with the token as cursor), refusals, Ghostty replies, a second exchange, logout and the post-logout `401` carry neither; overview keys are `banner`, `items`, `next`. `t_private_browser_http_overview_of_populated_rows_has_approved_key_paths`: through HTTP, an overview of a fully populated Project, its Goal, a Task with a stored phase, a Task with a pipeline phase and a withheld Task (each element checked to be present first) has only approved JSON key paths at every depth, compared as lists of whole keys (so a single key `details/name` is not the approved `details` then `name`), and carries the public synthetic marker in each public text field (Project name and root, Goal title, Task title and worktree). `t_private_browser_http_overview_carries_no_private_marker_or_credential`: the same pages carry neither the private synthetic marker, held in the rrxd identity (state path) that the overview never shows, nor the view token or the launch code. `t_private_browser_key_paths_keep_key_boundaries`: the path checker approves the nested `details`/`name` path and refuses `details/name`, `name/is` and `items/details` as single keys. `t_private_browser_websocket_messages_carry_no_credentials`: through the production WebSocket handler, with a second delivery in flight when the session ends through `/api/session/end`, `ready`, frames, `grant`, `refused`, `delivery`, `revoked` (with one delivery entry) and the logout reply (with the same entry) and the delivery ring carry neither credential, each message's key paths stay within an approved list per type, and each delivery entry has exactly the approved fields; every awaited message and delivery start has a deadline (`UNTIL`) and a missing one names itself. |
| Paste confirmation | `t_paste_requires_confirmation_for_non_tab_controls` checks that `PASTE_CONTROL` has no flags (a `g` or `y` flag would make `.test()` keep `lastIndex`), the paste control range, and that cancellation returns before the handler sends bytes. |

T-RENDER also checks that the grant buttons put autofocus on Cancel, that
xterm.js gets a no-op link handler, that `visible` escapes representative
bidi and zero-width format characters, and that the app script has no direct
`window.open` or assignments to `location`, `location.href`, `.href`, `.src`
or `.action`. The page uses `history.replaceState` to strip the launch fragment
from the current history entry. Static HTML asset references are checked
against the served assets.

### Step B mutations

The Results table records the isolated security scan checks. The other
mutations are pending host verification.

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
| Add `style = "…"` (spaces around `=`), `STYLE=…` or `onclick = …` to a tag of `index.html` | `t_render_index_names_the_build_and_loads_only_listed_assets` |
| Load `src='/x.js'` (single quotes) or `src=/x.js` (unquoted) | `t_render_index_names_the_build_and_loads_only_listed_assets` |
| Write a title with `node["inner" + "HTML"] = …` or call `document["write"](…)` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Call or assign a computed member with a variable name (`node[name] = …`) | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Pass a variable holding a string to `setTimeout` (`const s = "…"; setTimeout(s, 0)`) | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Set text with `innerText` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Make the body of `visible` `return String(value);`, keeping `CONTROL` | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Narrow `CONTROL` to `[\u0000-\u001f]` (DEL and C1 pass) | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Replace with the character itself instead of `\xNN` | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Restrict the paste guard to CR and LF, include tab, or let cancellation reach the send | `t_paste_requires_confirmation_for_non_tab_controls` |
| Remove Cancel's autofocus or put autofocus on Allow input | `t_render_index_names_the_build_and_loads_only_listed_assets` |
| Remove the no-op xterm.js link handler or add an activation body | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Add `window.open` or assign to `location`, `location.href`, `.href`, `.src` or `.action` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Omit a tested bidi or zero-width character from `CONTROL` or stop showing it as `\u{…}` | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Add a key to `details` of an overview Project, to `status` of a Goal or to `phase` of a Task (for example `ProjectDetails::updated_at` renamed, or a raw `CockpitProjectFields` serialised) | `t_private_browser_http_overview_of_populated_rows_has_approved_key_paths` |
| Add a key to the delivery entries of `revoked` only (not to `delivery`), or to the logout reply entries | `t_private_browser_websocket_messages_carry_no_credentials` |
| Carry the token in a delivery result (`revoked` or the logout reply) | `t_private_browser_websocket_messages_carry_no_credentials` |
| Drop the `grant` reply (the test ends within `UNTIL` naming `grant`) | `t_private_browser_websocket_messages_carry_no_credentials` |
| Remove the `g` flag of `CONTROL`, or add another flag | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Add the `g` flag (or `y`) to `PASTE_CONTROL` | `t_paste_requires_confirmation_for_non_tab_controls` |
| Remove `.padStart(2, "0")` or `.padStart(4, "0")` from `visible`, or change a width or the `0xff` boundary | `t_render_visible_escapes_control_characters_and_keeps_text` |
| Pass a string variable named `asyncText` (or `functionText`) to `setTimeout` | `t_render_app_assets_have_no_markup_or_code_sinks` |
| Keep `OVERVIEW_PAGES` at 64, or any value other than 129 | `t_overview_poll_reads_one_whole_snapshot` |
| Save the cursor for the next poll (`overview.resume = …`) | `t_overview_poll_reads_one_whole_snapshot` |
| Join the keys of a path into one string in `key_paths` | `t_private_browser_key_paths_keep_key_boundaries` |
| Add a single key `details/name` to an overview Project | `t_private_browser_http_overview_of_populated_rows_has_approved_key_paths` |
| Drop the public marker from a public text field of an overview item | `t_private_browser_http_overview_of_populated_rows_has_approved_key_paths` |
| Serialise the rrxd identity (state path) into an overview page | `t_private_browser_http_overview_carries_no_private_marker_or_credential` |

### Step B page fixes after the first review

The page's asynchronous continuations are cancelled by generations, one
mechanism for the four races found (late replies and completions reviving an
ended state):

- Session generation: logout, `pagehide`, `401` and `reload_required`
  advance it at once. A late reply of the launch-code exchange, the overview,
  Ghostty or logout, and the overview timer, change nothing after that; the
  terminal list and the View buttons are removed at the logout click.
- Grant generation: Revoke, a hold, an ended grant and the end of the view
  advance it; a `grant` reply is adopted only for a request of the current
  generation, so a reply between the Revoke click and `revoked` leaves input
  disabled and sends nothing.
- Logout order: the end request goes first while the connected view is held;
  the view is closed after the reply, and both the `revoked` list and the
  reply's list are shown. A failed request is shown as unconfirmed ("may
  still arrive"), not as "no delivery in flight".
- Shown frame: `shownFrameId` moves only in the completion callback of the
  xterm.js write, which checks the view generation and the terminal.
- Overview paging: up to 64 pages per poll, continued from the cursor by the
  next poll while the revision holds; a continuation that restarts at the
  Projects scope drops the rows read so far.
- Observation time and read time are shown apart; a failed read keeps the
  last page with its age; invalid rows of a scope and withheld Goal reasons
  are shown; Tasks without a known worktree are not `ambiguous`; the bytes a
  view dropped stay visible after a switch to another view.

### Step B page fixes after the third review

The review ended at its third round. Only the findings that change what the
page shows were fixed; the test-strength finding (T-RENDER still accepting a
`return` split by a newline and `function () {} + ""` as a timer) and the
Lows were recorded in #126.

- Logout: the held view's connection is kept until its `revoked` arrives
  (at most `LOGOUT_LATE_MS`) whether or not the report still has an
  unresolved delivery, so a delivery the server settled before the end request
  and listed only in `revoked` is shown whichever of the end reply and
  `revoked` arrives first. Only `revoked`, the end of the connection or
  `LOGOUT_LATE_MS` releases it; a late `delivery` or `refused` that settles
  the last open entry no longer does. Until then an empty report reads
  "waiting for the view's final list", not "No delivery was in flight".
- Observation times are shown as clock times (`observed at …`, or the age
  before the read with the read's time) instead of a relative "ago" fixed at
  render time, so a run of polls discarded by revision changes cannot leave a
  stale "observed 0s ago". The Project update time is shown as its clock time
  only.

### Step B page fixes after the second review

The same kinds of findings came twice (logout outcomes, overview paging,
test loopholes), so the second fixes remove paths instead of patching them.
They replace the "Logout order" and "Overview paging" items above.

- Logout report (Sol Medium 3): at the click, the page copies the delivery
  in flight in the tab (connection and delivery ID) into one logout report.
  The report lists the union of the copied deliveries, the `revoked` entries
  and the end reply's entries. Each shows its confirmed outcome (`delivery`
  or `refused` on the view, an entry of `revoked` or of the reply) or "no
  outcome reported: may still arrive". "No delivery was in flight at logout"
  appears only when the reply succeeded and the union is empty, so a delivery
  copied at the click is never shown as absent, whatever order the reply and
  the WebSocket results arrive in. After the reply the view ends; while a
  copied delivery has no outcome, its connection is kept (at most 10 s,
  closed by `revoked`, by the last outcome, by `pagehide` or by the timer),
  and its late `delivery`, `refused` and `revoked` change the report only.
- Overview (Sol Medium 5): no cursor is kept between polls. Each poll reads
  from the first page until a page has no `next`, at most 129 pages
  (`COCKPIT_SNAPSHOT_BYTES / COCKPIT_OVERVIEW_PAGE_BYTES` rounded up, plus
  one); a larger snapshot is shown as partial. When a later page begins with
  the Projects scope (the revision changed during the read), the poll's rows
  are dropped, the shown snapshot stays and the freshness line says the read
  was dropped. Polls never overlap: the next starts an interval after the
  previous ended. The master design's overview paragraph says the same.
- T-RENDER and paste (Sol Medium 7, Opus Low-A): the tests read the flags of
  the regex literals (`CONTROL` exactly `g`, `PASTE_CONTROL` none), check the
  replacement function of `visible` as written, including both zero pads
  (`\u{…}` now has at least four digits), and accept a timer argument only as
  a function expression, an arrow or a declared function name.
- T-PRIVATE-BROWSER (Sol Medium 8): key paths are collected and compared as
  lists of keys, not joined strings. The public marker is checked in each
  public text field, and a separate test checks that a private marker (in
  the rrxd identity) and the credentials are absent.

Tests added: `t_overview_poll_reads_one_whole_snapshot`,
`t_private_browser_key_paths_keep_key_boundaries`,
`t_private_browser_http_overview_carries_no_private_marker_or_credential`;
tests changed: `t_render_app_assets_have_no_markup_or_code_sinks`,
`t_render_visible_escapes_control_characters_and_keeps_text`,
`t_paste_requires_confirmation_for_non_tab_controls`,
`t_private_browser_http_overview_of_populated_rows_has_approved_key_paths`,
`t_private_browser_websocket_messages_carry_no_credentials` (key paths as
lists). `populated_overview` takes the private marker as a second argument.

Residual: the sweep gives the snapshot a new revision at every applied page
(one turn a second), so a read that takes longer than a turn is dropped. A
snapshot near the byte bound (over 100 pages) may then not be shown until a
read completes between two turns. The headed check below records whether a
65-page snapshot is read to its end under the normal sweep.

The repository has no browser JavaScript test harness and this step adds no
dependency, so these page behaviours have no in-process test. They are
carried over as conditions of the headed Chrome check below.

### Headed Chrome checks for the security fixes (#123)

- Open the grant dialog on a synthetic pane. Verify that focus starts on
  Cancel and pressing Enter closes the dialog without sending `grant_request`.
- With a grant on a synthetic pane, paste printable text with a tab and verify
  there is no confirmation. Test pastes with a line break, a non-newline C0
  control, DEL and C1. Verify the prompt describes control characters and
  Cancel sends no `input`. With a line break, accepting the prompt sends the
  normalised line break. A key pressed directly follows the usual input path.
- Verify a synthetic pane frame containing an OSC 8 link gives no clickable
  URL and opens no new tab. T-RENDER separately checks the xterm.js handler.
- Verify that bidi and zero-width characters in synthetic pane identity
  text appear as escapes in the grant dialog.
- `visible` at run time (the Rust tests read its source only): give a
  synthetic Project, Goal or Task title, a path and a pane name each holding
  several control and format characters, for example
  `a\x01b\x1b[31m\x07\x7f\x80\x9fc؜​‮⁦﻿d`, and
  verify the page shows every one of them escaped, in order:
  `a\x01b\x1b[31m\x07\x7f\x80\x9fc\u{061c}\u{200b}\u{202e}\u{2066}\u{feff}d`
  (two hex digits after `\x`, four inside `\u{…}`; none left unescaped after
  the first).
- Logout report: with a delivery in flight (a slow target), click End
  session and verify the list names that delivery. Repeat with the delivery
  finishing just before the click is processed (the server lists nothing in
  the reply): the list shows the delivery with its `delivery` outcome, or
  "may still arrive", never "No delivery was in flight at logout". With
  `/api/session/end` blocked, the list says the deliveries could not be
  confirmed and still names the copied delivery.
- Overview: with a synthetic snapshot of more than 64 pages and the normal
  sweep running, verify the page reaches the last rows (no "Partial"), keeps
  them on screen across later polls, and never shows rows of two revisions
  together. Record whether reads are dropped because the snapshot changed
  during them (the freshness line says so).

### Carried over: R5-M9 in the browser (headed Chrome, #123)

R5-M9 on the page is confirmed after the tmux adapter (#120) lists panes, in
the headed Chrome check of #123 (design §18.4, steps 5 and 9). Frames are
delayed without stopping the page (a breakpoint would also stop the action
under test): DevTools CPU throttling at its highest setting and a pane that
redraws a full screen of colored output continuously (for example a loop
printing 24-bit SGR lines), so several frames arrive while an xterm.js write
is still being parsed and a render is pending. "Hold" below means acting
while frames keep arriving under that load. For each case the view must show
nothing of the ended view after the action, the `pane-status` must name the
end, and the WebSocket frames panel must show no `input` sent after the
action.

1. Control: under the same load and before any end, frames are drawn and the
   status shows "Showing frame N"; the grant button enables only after the
   first write completes.
2. `revoked`: under load, run `rrx cockpit revoke` for the session: no frame
   is drawn afterwards and the status keeps "View ended", not "Showing frame
   N" of a frame received before.
3. Close: under load, click Close view: the screen stays empty.
4. Logout: under load with a delivery in flight (a slow target), click End
   session: the screen clears at once, the View buttons disappear, no frame
   is drawn afterwards, and the delivery list shows the delivery from
   `revoked` and from the reply; with `/api/session/end` blocked in the
   DevTools network panel, the list says the deliveries could not be
   confirmed.
5. `pagehide`: under load, navigate away and back (bfcache): nothing of the
   old view is drawn and the page shows no session.
6. Another view: under load on view A with typed bytes waiting, click View
   on B: only B's frames are drawn, and the dropped byte count of A stays in
   the delivery list.
7. Revoke race: click Allow input, confirm, and click Revoke before the
   `grant` reply arrives (widen the window with DevTools CPU throttling at
   its highest setting; a breakpoint would also stop the click). If the
   `grant` frame appears in the WebSocket panel after the Revoke click, the
   input box must stay disabled and no `input` is sent. If the window cannot
   be produced, record the case as not reproduced.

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
| `cargo fmt --all -- --check` | `91574988` | | pass |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | `91574988` | | pass |
| `cargo build --locked -p rrx --bins` | `91574988` | | pass |
| `cargo test --locked -p rrx --lib cockpit::` (subset, not the workspace run; includes the step B browser tests) | `91574988` | 100 | pass |
| `cargo test --locked --workspace --no-fail-fast` | | | not run yet (part of `scripts/local-ci.sh`) |
| `/bin/bash scripts/test-outside.sh cockpit-serve` | `91574988` | 10 | pass |
| `scripts/local-ci.sh` | | | |
| Step B mutations on the real `browser.rs` (one at a time, `--exact`, files restored byte for byte, worktree clean afterwards) | `91574988` | 16 | 16 detected (table below) |
| `node --check crates/rrx/src/cockpit/assets/cockpit.js` | `d6b69faa` + security fix diff | 1 | pass |
| `rustfmt --check --edition 2024 crates/rrx/src/cockpit/server/tests/browser.rs` | `d6b69faa` + security fix diff | 1 | pass |
| Security scan assertions isolated from `browser.rs` (`rustc --edition 2024 --test`), with the app assets embedded directly | `d6b69faa` + security fix diff | 4 assertion groups, 16 mutations, 1 read-only control | pass, each mutation tripped its expected assertion |
| Cockpit JavaScript run in memory with stub DOM, WebSocket, xterm.js and fetch | `d6b69faa` + security fix diff | 6 groups | pass, including all 64 paste control characters and all 16 format characters |
| `node --check crates/rrx/src/cockpit/assets/cockpit.js` | `bad751b9` + second-review fix diff | 1 | pass |
| Step B page in headed Chrome with empty synthetic state, no rrxd (launch-code exchange and fragment cleared, label matches the launcher, `rrxd_absent`, empty terminal list, Ghostty `rate_limited`, End session clears the page, `localhost` gets the fixed 421 body, no console messages) | `e6d6d5db` | 1 run | pass; pane view, colours, input and R5-M9 need the #120 adapter (#123) |
| P-C1 and P-C2, headed Chrome | | | |

Step B mutations observed at `91574988`:

| Mutation | Named test | Result |
| --- | --- | --- |
| Serve any asset path that starts with a listed name | `t_assets_closed_list_with_fixed_types_after_the_host_check` | detected |
| Add an `onclick` attribute to `index.html` | `t_render_index_names_the_build_and_loads_only_listed_assets` | detected |
| Remove Cancel's `autofocus` | `t_render_index_names_the_build_and_loads_only_listed_assets` | detected |
| Assign `textContent` without `visible` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Write `node["inner" + "HTML"]` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Store a value in `sessionStorage` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Call `window.open` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Remove the no-op `linkHandler` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Pass a string variable named `asyncText` to `setTimeout` | `t_render_app_assets_have_no_markup_or_code_sinks` | detected |
| Drop the `g` flag of `CONTROL` | `t_render_visible_escapes_control_characters_and_keeps_text` | detected |
| Narrow `CONTROL` to C0 | `t_render_visible_escapes_control_characters_and_keeps_text` | detected |
| Remove the `padStart` of the `\xNN` form | `t_render_visible_escapes_control_characters_and_keeps_text` | detected |
| Limit the paste guard to CR and LF | `t_paste_requires_confirmation_for_non_tab_controls` | detected |
| Add the `g` flag to the paste guard | `t_paste_requires_confirmation_for_non_tab_controls` | detected |
| Cap the overview poll at 64 pages | `t_overview_poll_reads_one_whole_snapshot` | detected |
| Change one byte of the vendored xterm.js | `t_render_vendored_xterm_matches_the_recorded_digests` | detected |
