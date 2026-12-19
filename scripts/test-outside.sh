#!/bin/bash

main() {
    # Remove the GitHub tokens before any command runs, so no helper or
    # wrapper started by this entry can read them. The caller's environment
    # is trusted: shell functions or BASH_ENV it exports run before this line
    # and already hold whatever the caller holds.
    unset GITHUB_TOKEN GH_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN
    local script_path="${BASH_SOURCE[0]}"
    local script_dir=.
    if [[ $script_path == */* ]]; then
        script_dir="${script_path%/*}"
    fi
    CDPATH= cd -P -- "$script_dir/.." || return 2

    local LC_ALL=C
    local available='Available tests: rrxd-endpoint cockpit-serve cockpit-tmux-qualify cockpit-ghostty-qualify cockpit-ghostty-qualify-granted cockpit-tmux-adapter cockpit-tmux-visual cockpit-accept'
    local name names_pattern='^[A-Za-z0-9][A-Za-z0-9_.:=/-]{0,127}$'
    if [ "$#" -eq 0 ] || [ "$#" -gt 8 ]; then
        printf '%s\n' "$available" >&2
        return 2
    fi
    for name in "$@"; do
        if [[ ! $name =~ $names_pattern || $name == *..* ]]; then
            printf '%s\n' "$available" >&2
            return 2
        fi
        case "$name" in
            rrxd-endpoint|cockpit-serve|cockpit-tmux-qualify|cockpit-ghostty-qualify|cockpit-ghostty-qualify-granted|cockpit-tmux-adapter|cockpit-tmux-visual|cockpit-accept) ;;
            *) printf '%s\n' "$available" >&2; return 2 ;;
        esac
    done
    if [[ ${HOME-} != /* || ${TMPDIR-} != /* ]]; then
        printf '%s\n' 'HOME and TMPDIR must be absolute paths' >&2
        return 2
    fi

    local log_root="$PWD/.rrx/test-outside"
    if [[ -L $PWD/.rrx || -L $log_root ]]; then
        printf '%s\n' 'The outside test log directories must not be symlinks' >&2
        return 2
    fi

    qualify() (
        local name="$1" test_name tool= socket= temp= evidence= log= sha= dirty= resume=
        local -a runner=(/usr/bin/env)
        evidence="$log_root/$name"
        [ ! -L "$evidence" ] || return 2
        mkdir -p -- "$evidence" || return 2
        log=$(mktemp "$evidence/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        case "$name" in
            cockpit-tmux-qualify|cockpit-tmux-visual)
                test_name=cockpit::qualify::tmux::cockpit_tmux_qualify
                # The visual P-T8 part needs the operator's Ghostty client of
                # the fixture server; it runs from the controlling terminal.
                [ "$name" != cockpit-tmux-visual ] ||
                    test_name=cockpit::tmux::outside::p_t8_ghostty_visual_comparison
                case "$(/usr/bin/uname -s):$(/usr/bin/uname -m)" in
                    Darwin:arm64) tool=/opt/homebrew/bin/tmux ;;
                    Darwin:*) tool=/usr/local/bin/tmux ;;
                    *) tool=/usr/bin/tmux ;;
                esac
                if [ ! -x "$tool" ]; then
                    printf '%s\n' 'fixed tmux executable is unavailable' >>"$log"
                    return 1
                fi
                ;;
            cockpit-ghostty-qualify|cockpit-ghostty-qualify-granted)
                test_name=cockpit::qualify::ghostty::cockpit_ghostty_qualify
                # The granted entry resumes after P-G3 with consent already
                # granted; P-G3 evidence comes only from a full run.
                [ "$name" != cockpit-ghostty-qualify-granted ] || resume=1
                if [ "$(/usr/bin/uname -s)" != Darwin ]; then
                    printf '%s\n' 'Ghostty qualification requires macOS' >>"$log"
                    return 1
                fi
                # Screenshots fail once the display sleeps, and the unattended
                # P-G6 loops outlast the idle timeout. Keep the display and
                # the system awake for the run only.
                runner=(/usr/bin/caffeinate -d -i)
                ;;
            *) return 2 ;;
        esac
        local tmp_pattern='^/[A-Za-z0-9_./-]+$'
        [[ $TMPDIR =~ $tmp_pattern ]] || return 2
        local physical_temp
        physical_temp=$(CDPATH= cd -P -- "$TMPDIR" && pwd -P) || return 2
        [[ $physical_temp =~ $tmp_pattern ]] || return 2
        temp=$(mktemp -d "$physical_temp/rrx-o.XXXXXX") || return 2
        socket="$temp/s"
        cleanup_qualification() {
            local probe status tries=0
            if [[ -n $tool && -f "$temp/tmux-owned" && -S $socket ]]; then
                # kill-server's status is no evidence either way: it fails on
                # a server that already stopped (the socket stays) and can
                # succeed before the server is gone. Remove the directory only
                # once a no-start client exits normally with a non-zero
                # status and tmux's own no-server line for this socket; any
                # other result, a signal exit included, keeps it.
                /usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" LANG=en_US.UTF-8 \
                    "$tool" -N -S "$socket" kill-server >/dev/null 2>&1
                while :; do
                    probe=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" \
                        LANG=en_US.UTF-8 "$tool" -N -S "$socket" list-sessions 2>&1 >/dev/null)
                    status=$?
                    [ "$status" -eq 0 ] || break
                    tries=$((tries + 1))
                    [ "$tries" -lt 50 ] || return 1
                    /bin/sleep 0.1
                done
                # Bash reports a signal exit as 128 plus the signal number.
                [ "$status" -le 128 ] || return 1
                case "$probe" in
                    "no server running on $socket" | \
                        "error connecting to $socket (No such file or directory)") ;;
                    *) return 1 ;;
                esac
            fi
            rm -rf -- "$temp"
        }
        trap 'cleanup_qualification || exit 1' EXIT
        trap 'exit 130' INT
        trap 'exit 143' TERM
        sha=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git rev-parse --verify HEAD) || return 2
        dirty=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git --no-optional-locks -c core.fsmonitor=false status \
            --porcelain --untracked-files=normal --ignore-submodules=all) || return 2
        if [ -n "$dirty" ]; then
            printf '%s\n' 'source_tree=dirty (qualification evidence only)' >>"$log"
        else
            printf '%s\n' 'source_tree=clean' >>"$log"
        fi
        if [ "${#socket}" -ge 104 ]; then
            printf '%s\n' 'temporary socket path exceeds the platform limit' >>"$log"
            return 2
        fi
        if ! TMPDIR="$temp" RRX_QUALIFY_TEMP="$temp" RRX_QUALIFY_COMMIT="$sha" \
            RRX_QUALIFY_EVIDENCE="$evidence" RRX_QUALIFY_GHOSTTY_RESUME="$resume" \
            /usr/bin/env -u GITHUB_TOKEN -u GH_TOKEN \
            -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
            "${runner[@]}" cargo test -p rrx --locked --offline --lib -- --ignored --test-threads=1 --exact \
            --show-output "$test_name" >>"$log" 2>&1; then
            return 1
        fi
        [ "$(grep -Fxc -- "test $test_name ... ok" "$log")" -eq 1 ] &&
            grep -Eq '^test result: ok\. 1 passed; 0 failed;' "$log"
    )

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
        if ! TMPDIR="$outside_temp" /usr/bin/env -u GITHUB_TOKEN -u GH_TOKEN \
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
        if ! TMPDIR="$outside_temp" /usr/bin/env -u GITHUB_TOKEN -u GH_TOKEN \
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

    run_cockpit_tmux_adapter() (
        local -a adapter_tests=(
            cockpit::tmux::outside::p_t4_socket_path_and_restart
            cockpit::tmux::outside::p_t7_input_bytes_and_restricted_set
            cockpit::tmux::outside::p_t8_snapshot_modes_size_and_markers
            cockpit::tmux::outside::p_t9_maximum_frame
            cockpit::tmux::outside::p_t14_last_output_time
            cockpit::tmux::outside::p_t13::p_t13_handed_then_lost_revocation
        )
        local evidence="$log_root/cockpit-tmux-adapter"
        [ ! -L "$evidence" ] || return 2
        mkdir -p -- "$evidence" || return 2
        local log tool physical_temp temp socket sha test_name ran=0
        log=$(mktemp "$evidence/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        case "$(/usr/bin/uname -s):$(/usr/bin/uname -m)" in
            Darwin:arm64) tool=/opt/homebrew/bin/tmux ;;
            Darwin:*) tool=/usr/local/bin/tmux ;;
            *) tool=/usr/bin/tmux ;;
        esac
        if [ ! -x "$tool" ]; then
            printf '%s\n' 'fixed tmux executable is unavailable' >>"$log"
            return 1
        fi
        local tmp_pattern='^/[A-Za-z0-9_./-]+$'
        [[ $TMPDIR =~ $tmp_pattern ]] || return 2
        physical_temp=$(CDPATH= cd -P -- "$TMPDIR" && pwd -P) || return 2
        [[ $physical_temp =~ $tmp_pattern ]] || return 2
        temp=$(mktemp -d "$physical_temp/rrx-o.XXXXXX") || return 2
        socket="$temp/s"
        cleanup_adapter() {
            local probe status tries=0
            if [[ -f "$temp/tmux-owned" && -S $socket ]]; then
                /usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" LANG=en_US.UTF-8 \
                    "$tool" -N -S "$socket" kill-server >/dev/null 2>&1
                while :; do
                    probe=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" LANG=en_US.UTF-8 \
                        "$tool" -N -S "$socket" list-sessions 2>&1 >/dev/null)
                    status=$?
                    [ "$status" -eq 0 ] || break
                    tries=$((tries + 1))
                    [ "$tries" -lt 50 ] || return 1
                    /bin/sleep 0.1
                done
                [ "$status" -le 128 ] || return 1
                case "$probe" in
                    "no server running on $socket" | \
                        "error connecting to $socket (No such file or directory)") ;;
                    *) return 1 ;;
                esac
            fi
            rm -rf -- "$temp"
        }
        trap 'cleanup_adapter || { printf "cleanup failed: %s\n" "$temp" >>"$log"; exit 1; }' EXIT
        trap 'exit 130' INT
        trap 'exit 143' TERM

        [ "${#socket}" -lt 104 ] || return 2
        sha=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git rev-parse --verify HEAD) || return 2
        local dirty
        dirty=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git --no-optional-locks -c core.fsmonitor=false status \
            --porcelain --untracked-files=normal --ignore-submodules=all) || return 2
        if [ -n "$dirty" ]; then
            printf '%s\n' 'source_tree=dirty (adapter evidence only)' >>"$log"
        else
            printf '%s\n' 'source_tree=clean' >>"$log"
        fi

        if ! TMPDIR="$temp" RRX_QUALIFY_TEMP="$temp" RRX_QUALIFY_COMMIT="$sha" \
            /usr/bin/env -u GITHUB_TOKEN -u GH_TOKEN -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
            cargo test -p rrx --locked --offline --lib -- --ignored --test-threads=1 --exact \
            --show-output "${adapter_tests[@]}" >>"$log" 2>&1; then
            return 1
        fi
        for test_name in "${adapter_tests[@]}"; do
            if [ "$(grep -Fxc -- "test $test_name ... ok" "$log")" -eq 1 ]; then
                ran=$((ran + 1))
            else
                printf 'missing or repeated: %s\n' "$test_name" >>"$log"
            fi
        done
        [ "$ran" -eq "${#adapter_tests[@]}" ] &&
            grep -Eq "^test result: ok\. ${#adapter_tests[@]} passed; 0 failed;" "$log" || return 1
        local cleanup_status=0
        cleanup_adapter || cleanup_status=$?
        trap - EXIT
        if [ "$cleanup_status" -ne 0 ]; then
            printf 'cleanup failed: %s\n' "$temp" >>"$log"
            return 1
        fi
        printf 'cockpit-tmux-adapter PASS (%s tests)\n' "$ran"
    )

    run_cockpit_accept() (
        local log_dir="$log_root/cockpit-accept" log temp physical_temp sha dirty
        [ ! -L "$log_dir" ] || return 2
        mkdir -p -- "$log_dir" || return 2
        log=$(mktemp "$log_dir/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        physical_temp=$(CDPATH= cd -P -- "$TMPDIR" && pwd -P) || return 2
        local tmp_pattern='^/[A-Za-z0-9_./-]+$'
        [[ $TMPDIR =~ $tmp_pattern && $physical_temp =~ $tmp_pattern ]] || return 2
        TMPDIR="$physical_temp"
        temp=$(mktemp -d "$TMPDIR/rrx-o.XXXXXX") || return 2
        cleanup_accept() {
            if [ -e "$temp/accept-active" ]; then
                printf 'cleanup unconfirmed: %s\n' "$temp" | /usr/bin/tee -a "$log" >&2
                return 1
            fi
            rm -rf -- "$temp"
        }
        trap 'cleanup_accept || exit 1' EXIT
        trap 'exit 130' INT
        trap 'exit 143' TERM
        temp="${physical_temp%/}/${temp##*/}"
        # The cockpit binds <state>.cockpit/s. rrxd and tmux use their own
        # short, fixed per-machine roots and are checked by the harness.
        if [ "${#temp}" -ge 92 ]; then
            printf '%s\n' 'temporary socket path exceeds the platform limit' >>"$log"
            return 2
        fi
        sha=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git rev-parse --verify HEAD) || return 2
        dirty=$(/usr/bin/env -i PATH=/usr/bin:/bin HOME="$temp" GIT_CONFIG_NOSYSTEM=1 \
            /usr/bin/git --no-optional-locks -c core.fsmonitor=false status \
            --porcelain --untracked-files=normal --ignore-submodules=all) || return 2
        if [ -n "$dirty" ]; then
            printf '%s\n' 'source_tree=dirty (acceptance evidence only)' >>"$log"
        else
            printf '%s\n' 'source_tree=clean' >>"$log"
        fi

        local target="$PWD/target" test_name=cockpit::qualify::accept::cockpit_accept
        local -a scrub=(env -u GITHUB_TOKEN -u GH_TOKEN -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN)
        TMPDIR="$temp" "${scrub[@]}" cargo build -p rrx --bin rrx --release --locked \
            --offline --target-dir "$target" >>"$log" 2>&1 || return 1
        # Keep stdin interactive for fixture controls and stream the checklist
        # and evidence while the fixture is live. tee survives terminal INT so
        # the harness can finish cleanup and write its last records.
        TMPDIR="$temp" RRX_QUALIFY_TEMP="$temp" RRX_QUALIFY_COMMIT="$sha" \
            RRX_ACCEPT_BINARY="$target/release/rrx" "${scrub[@]}" \
            cargo test -p rrx --locked --offline --target-dir "$target" --lib -- \
            --ignored --test-threads=1 --exact --nocapture "$test_name" 2>&1 | \
            (trap '' TERM; exec /usr/bin/tee -i -a "$log")
        local -a pipeline_status=("${PIPESTATUS[@]}")
        [ "${pipeline_status[0]}" -eq 0 ] && [ "${pipeline_status[1]}" -eq 0 ] &&
            grep -Eq '^test result: ok\. 1 passed; 0 failed;' "$log"
    )

    local status result=0
    for name in "$@"; do
        status=0
        case "$name" in
            rrxd-endpoint) run_rrxd_endpoint rrxd-endpoint || status=$? ;;
            cockpit-serve) run_cockpit_serve || status=$? ;;
            cockpit-accept)
                if run_cockpit_accept; then
                    printf '%s\n' 'cockpit-accept PASS (fixture run; see condition records)'
                else
                    printf '%s\n' 'cockpit-accept FAIL'
                    status=1
                fi
                ;;
            cockpit-tmux-adapter)
                if ! run_cockpit_tmux_adapter; then
                    printf '%s FAIL\n' "$name"
                    status=1
                fi
                ;;
            cockpit-tmux-qualify|cockpit-tmux-visual|cockpit-ghostty-qualify|cockpit-ghostty-qualify-granted)
                if qualify "$name"; then
                    printf '%s PASS (1 test)\n' "$name"
                else
                    printf '%s FAIL\n' "$name"
                    status=1
                fi
                ;;
        esac
        if [ "$status" -gt "$result" ]; then
            result=$status
        fi
    done
    return "$result"
}

main "$@"; exit $?
