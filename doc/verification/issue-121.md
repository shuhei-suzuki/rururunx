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
| P-C1 and P-C2, headed Chrome | | | |
