# Issue 121 verification record

Design and mutations are in `doc/design/issue-117-cockpit-design.md` §18.
The carried conditions are R5-H2, R5-M9 and R5-M10 in
`doc/verification/issue-117.md`.

## Step A tests

| Condition | Test and property |
| --- | --- |
| T-HOST | `t_host_only_canonical_address` checks exact and unique Host and the fixed 421 body. |
| T-ORIGIN | `t_origin_checks_http_and_upgrade` checks POST, JSON, Origin, Fetch Metadata and the HTTP and WebSocket build identifiers. |
| T-NOCRED | `t_nocred_and_security_headers_on_success_and_refusal` checks the response policy and absence of CORS and cookies across route outcomes. |
| T-AUTH | `t_auth_one_atomic_exchange_and_process_local_token` races 32 exchanges and checks process-local tokens. `t_auth_launch_idle_and_absolute_expiration` checks monotonic expiry. `t_auth_websocket_first_message_deadline` checks the first-message deadline with an in-memory transport. |
| T-SEP | `t_sep_view_only_cannot_grant_and_http_has_no_write_route` checks view-only and grantless sessions and the closed routes. |
| Overview | `t_overview_uses_published_snapshot_while_rrxd_is_waiting` checks that a pending sweep request does not block or supply the browser response. |
| T-NOAUTO | `t_noauto_admission_capture_and_reconnect_never_grant` checks that observation, admission and reconnect confer no input grant. |
| T-COMMIT | `t_commit_record_precedes_spawn_and_revocation_waits` holds the record between commit and spawn. `t_commit_handed_then_lost_and_timeout_are_final_unknown` checks two targets with lost and timed-out outcomes. `t_commit_freshness_busy_and_sequence` checks frame and grant expiry, busy state and monotonic delivery IDs. |
| T-GRANT-RACE | `t_grant_race_replacement_and_late_outcome_are_connection_scoped` covers replacement, disconnect, equal IDs and duplicate completion. `t_grant_race_ten_thousand_interleavings` checks attribution and no late spawn across 10,000 interleavings. |
| T-FRAME-REVOKE | `t_frame_revoke_aborts_the_marked_write_and_rejects_old_capture` checks the locked frame boundary and waits on the write mark. |
| T-RETAIN | `t_retain_ring_and_http_errors_do_not_carry_terminal_data_or_secrets` checks synthetic markers in transient records and error bodies. |
| T-BIND-NET | `t_bind_net_exact_loopback_address_and_rrxd_unix_endpoint` checks the address allowlist and the rrxd listener source. |
| `cockpit-serve` | `t_host_origin_and_bind_net_over_tcp` checks the production listener, Host, Origin and subprotocol. `t_auth_query_ignored_over_tcp` checks the source of WS credentials. `t_limits_tcp_preauth_headers_body_and_fragmented_websocket` checks the limits on live connections. `t_frame_revoke_tcp_discards_the_incomplete_websocket_message` pauses a TCP frame write before or during output. `t_retain_local_socket_round_trip_leaves_no_session_data_on_disk` exercises the private CLI socket and checks disk retention. |

## Results

| Command or condition | SHA | Count | Result |
| --- | --- | --- | --- |
| `cargo fmt --all -- --check` | | | |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | | | |
| `cargo test --locked --workspace --no-fail-fast` | | | |
| `/bin/bash scripts/test-outside.sh cockpit-serve` | | | |
| `scripts/local-ci.sh` | | | |
| P-C1 and P-C2, headed Chrome | | | |
