#!/bin/bash

main() {
    local script_path="${BASH_SOURCE[0]}"
    local script_dir=.
    if [[ $script_path == */* ]]; then
        script_dir="${script_path%/*}"
    fi
    CDPATH= cd -P -- "$script_dir/.." || return 2

    local LC_ALL=C
    local name names_pattern='^[A-Za-z0-9][A-Za-z0-9_.:=/-]{0,127}$'
    if [ "$#" -eq 0 ] || [ "$#" -gt 8 ]; then
        printf '%s\n' 'Available tests: rrxd-endpoint cockpit-serve' >&2
        return 2
    fi
    for name in "$@"; do
        if [[ ! $name =~ $names_pattern || $name == *..* || ( $name != rrxd-endpoint && $name != cockpit-serve ) ]]; then
            printf '%s\n' 'Available tests: rrxd-endpoint cockpit-serve' >&2
            return 2
        fi
    done
    if [[ ${HOME-} != /* || ${TMPDIR-} != /* ]]; then
        printf '%s\n' 'HOME and TMPDIR must be absolute paths' >&2
        return 2
    fi

    run_rrxd_endpoint() (
    # Every in-process test that binds the rrxd Unix endpoint and needs no
    # built `rrx` binary. The tests are not ignored: the host `cargo test`
    # (scripts/local-ci.sh) runs them with the rest. This entry is how a
    # Claude session runs them outside its sandbox, by exact name, and it
    # fails unless each one ran and passed.
    #
    # Left out: cli::daemon::tests::c_s1d_stop_without_response_is_unconfirmed_and_refusal_is_failed
    # calls ControlEndpoint::bind, and c_s1d_serve_exits_unsuccessfully_after_a_pending_stop
    # binds through serve_with_environment, but both hold a `Root` whose drop
    # runs `rrx daemon stop` with the built binary (and fails without it);
    # the other daemon tests start that binary. They stay in the host run.
    local -a endpoint_tests=(
        cli::endpoint::tests::actual_endpoint_connects_without_epoch_effect_and_refuses_second_publisher
        cli::endpoint::tests::discovery_refuses_changed_descriptor_and_actual_hello_without_deleting_it
        cli::endpoint::tests::c_s1e_protocol_1_hello_is_refused_before_any_request
        cli::endpoint::tests::c_s1e2_bind_replaces_known_leftovers_and_refuses_foreign
        cli::endpoint::tests::c_s4i_live_protocol_3_descriptor_is_invalid_not_absent
        cli::endpoint::tests::missing_or_symlinked_discovery_refuses_without_creating_state
        cli::endpoint::tests::actual_fifo_descriptor_refuses_connect_drop_and_stale_bind_without_blocking
        cli::transport::tests::t_a_proto_exact_discovery_and_replaceable_leftovers
    )

    local log_root="$PWD/.rrx/test-outside"
    local log_dir="$log_root/rrxd-endpoint"
    if [[ -L $PWD/.rrx || -L $log_root || -L $log_dir ]]; then
        printf '%s\n' 'The outside test log directories must not be symlinks' >&2
        return 2
    fi
    mkdir -p -- "$log_dir" || return 2
    outside_temp=$(mktemp -d "$TMPDIR/rrx-o.XXXXXX") || return 2
    trap 'rm -rf -- "$outside_temp"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM

    local log result=0 test_name ran
    for name in "$@"; do
        log=$(mktemp "$log_dir/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        if ! TMPDIR="$outside_temp" env -u GITHUB_TOKEN -u GH_TOKEN \
            -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
            cargo test -p rrx --locked --offline --lib -- --test-threads=1 --exact \
            "${endpoint_tests[@]}" >"$log" 2>&1; then
            printf '%s FAIL\n' "$name"
            result=1
            continue
        fi
        # A renamed or removed test selects nothing and cargo still exits 0.
        ran=0
        for test_name in "${endpoint_tests[@]}"; do
            if grep -Fxq -- "test $test_name ... ok" "$log"; then
                ran=$((ran + 1))
            else
                printf 'missing: %s\n' "$test_name" >>"$log"
            fi
        done
        if [ "$ran" -eq "${#endpoint_tests[@]}" ] &&
            grep -Eq "^test result: ok\. ${#endpoint_tests[@]} passed; 0 failed;" "$log"; then
            printf '%s PASS (%s tests)\n' "$name" "$ran"
        else
            printf '%s FAIL (%s of %s tests ran)\n' "$name" "$ran" "${#endpoint_tests[@]}"
            result=1
        fi
    done
    return "$result"
    )

    run_cockpit_serve() (
        # Every cockpit test that binds 127.0.0.1 or the private CLI socket.
        # Like rrxd-endpoint, the tests are not ignored, so the host
        # `cargo test` also runs them; this entry selects them by exact name
        # and fails unless each listed test ran and passed.
        local -a cockpit_tests=(
            cockpit::server::tests::t_host_origin_and_bind_net_over_tcp
            cockpit::server::tests::t_auth_query_ignored_over_tcp
            cockpit::server::tests::t_limits_tcp_preauth_headers_body_and_fragmented_websocket
            cockpit::server::tests::t_limits_tcp_responses_without_a_token_close_the_connection
            cockpit::server::tests::t_limits_tcp_other_sites_cannot_hold_the_preauth_budget
            cockpit::server::tests::t_limits_tcp_preauth_deadline_counts_from_accept
            cockpit::server::tests::t_nocred_tcp_parser_errors_have_the_policy_or_no_response
            cockpit::server::tests::t_frame_revoke_tcp_discards_the_incomplete_websocket_message
            cockpit::server::tests::t_revoke_all_cancels_a_pending_open
            cockpit::server::tests::t_retain_local_socket_round_trip_leaves_no_session_data_on_disk
        )
        local log_root="$PWD/.rrx/test-outside"
        local log_dir="$log_root/cockpit-serve"
        if [[ -L $PWD/.rrx || -L $log_root || -L $log_dir ]]; then
            printf '%s\n' 'The outside test log directories must not be symlinks' >&2
            return 2
        fi
        mkdir -p -- "$log_dir" || return 2
        outside_temp=$(mktemp -d "$TMPDIR/rrx-o.XXXXXX") || return 2
        trap 'rm -rf -- "$outside_temp"' EXIT
        trap 'exit 130' INT
        trap 'exit 143' TERM

        local log ran=0 test_name
        log=$(mktemp "$log_dir/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        if ! TMPDIR="$outside_temp" env -u GITHUB_TOKEN -u GH_TOKEN \
            -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
            cargo test -p rrx --locked --offline --lib -- --test-threads=1 --exact \
            "${cockpit_tests[@]}" >"$log" 2>&1; then
            printf '%s\n' 'cockpit-serve FAIL'
            return 1
        fi
        for test_name in "${cockpit_tests[@]}"; do
            if grep -Fxq -- "test $test_name ... ok" "$log"; then
                ran=$((ran + 1))
            else
                printf 'missing: %s\n' "$test_name" >>"$log"
            fi
        done
        if [ "$ran" -eq "${#cockpit_tests[@]}" ] &&
            grep -Eq "^test result: ok\. ${#cockpit_tests[@]} passed; 0 failed;" "$log"; then
            printf 'cockpit-serve PASS (%s tests)\n' "$ran"
        else
            printf 'cockpit-serve FAIL (%s of %s tests ran)\n' "$ran" "${#cockpit_tests[@]}"
            return 1
        fi
    )

    local status result=0
    for name in "$@"; do
        status=0
        case "$name" in
            rrxd-endpoint) run_rrxd_endpoint rrxd-endpoint || status=$? ;;
            cockpit-serve) run_cockpit_serve || status=$? ;;
        esac
        if [ "$status" -gt "$result" ]; then
            result=$status
        fi
    done
    return "$result"
}

main "$@"; exit $?
