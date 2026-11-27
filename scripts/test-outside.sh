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
        printf '%s\n' 'Available tests: rrxd-endpoint' >&2
        return 2
    fi
    for name in "$@"; do
        if [[ ! $name =~ $names_pattern || $name == *..* || $name != rrxd-endpoint ]]; then
            printf '%s\n' 'Available tests: rrxd-endpoint' >&2
            return 2
        fi
    done
    if [[ ${HOME-} != /* || ${TMPDIR-} != /* ]]; then
        printf '%s\n' 'HOME and TMPDIR must be absolute paths' >&2
        return 2
    fi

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

    local log result=0
    for name in "$@"; do
        log=$(mktemp "$log_dir/run.XXXXXX") || return 2
        printf '%s\n' "$log"
        if TMPDIR="$outside_temp" env -u GITHUB_TOKEN -u GH_TOKEN \
            -u GH_ENTERPRISE_TOKEN -u GITHUB_ENTERPRISE_TOKEN \
            cargo test -p rrx --locked --offline --lib -- --test-threads=1 --exact \
            cli::endpoint::tests::actual_endpoint_connects_without_epoch_effect_and_refuses_second_publisher \
            cli::endpoint::tests::c_s1e_protocol_1_hello_is_refused_before_any_request \
            cli::endpoint::tests::c_s1e2_bind_replaces_known_leftovers_and_refuses_foreign \
            cli::endpoint::tests::c_s4i_live_protocol_3_descriptor_is_invalid_not_absent \
            cli::transport::tests::t_a_proto_exact_discovery_and_replaceable_leftovers \
            >"$log" 2>&1; then
            printf '%s PASS\n' "$name"
        else
            printf '%s FAIL\n' "$name"
            result=1
        fi
    done
    return "$result"
}

main "$@"; exit $?
