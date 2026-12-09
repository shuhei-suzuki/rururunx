use std::time::Duration;

pub const COCKPIT_PAGE_MAXIMUM: usize = 32;
pub const COCKPIT_KEY_BYTES: usize = 64;
pub(crate) const COCKPIT_PAGE_DECODE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const COCKPIT_PROJECT_BODY_BYTES: usize = 64 * 1024;
pub(crate) const COCKPIT_GOAL_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const COCKPIT_TASK_BODY_BYTES: usize = 1024 * 1024;
pub(crate) const COCKPIT_GOAL_TASKS: usize = 4096;
pub(crate) const COCKPIT_PATH_BYTES: usize = 4096;
pub(crate) const COCKPIT_NAME_BYTES: usize = 256;
pub(crate) const COCKPIT_BRANCH_BYTES: usize = 255;
pub(crate) const COCKPIT_PHASE_BYTES: usize = 128;
pub(crate) const COCKPIT_TITLE_BYTES: usize = crate::runtime::control::GOAL_TITLE_BYTES;
pub(crate) const COCKPIT_ROOT_COMMITS: usize = 16;

pub(crate) const COCKPIT_DISCOVER_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COCKPIT_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COCKPIT_TIMEOUT_BACKOFF: Duration = Duration::from_secs(30);
pub(crate) const COCKPIT_SWEEP_INTERVAL: Duration = Duration::from_secs(1);
pub(crate) const COCKPIT_SWEEP_DEADLINE: Duration = Duration::from_millis(800);
pub(crate) const COCKPIT_SWEEP_REQUESTS: usize = 16;
pub(crate) const COCKPIT_SWEEP_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const COCKPIT_PROJECTS: usize = 64;
pub(crate) const COCKPIT_GOALS_PER_PROJECT: usize = 64;
pub(crate) const COCKPIT_CACHE_GOALS: usize = 256;
pub(crate) const COCKPIT_CACHE_TASKS: usize = 8192;
/// The generations of each scope the snapshot holds: the published chain
/// and the chain being read. Each generation keeps the count caps above.
pub(crate) const COCKPIT_GENERATIONS: usize = 2;
/// Rows the snapshot holds at most, over both generations.
pub(crate) const COCKPIT_HELD_PROJECTS: usize = COCKPIT_GENERATIONS * COCKPIT_PROJECTS;
pub(crate) const COCKPIT_HELD_GOALS: usize = COCKPIT_GENERATIONS * COCKPIT_CACHE_GOALS;
pub(crate) const COCKPIT_HELD_TASKS: usize = COCKPIT_GENERATIONS * COCKPIT_CACHE_TASKS;
/// Serialised row bytes of both generations together.
pub(crate) const COCKPIT_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const COCKPIT_OVERVIEW_PAGE_BYTES: usize = 256 * 1024;
pub(crate) const COCKPIT_SCOPE_RESTARTS_UNSTABLE: usize = 3;

pub(crate) const TMUX_COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COCKPIT_OBSERVE_INTERVAL: Duration = Duration::from_secs(5);
pub(crate) const COCKPIT_OBSERVATION_TTL: Duration = Duration::from_secs(15);
pub(crate) const COCKPIT_ACTIVE_WINDOW: Duration = Duration::from_secs(60);
pub(crate) const COCKPIT_ADMISSIONS: usize = 16;
pub(crate) const COCKPIT_LIST_BYTES: usize = 1024 * 1024;
pub(crate) const COCKPIT_FRAME_BYTES: usize = 1024 * 1024;
pub(crate) const COCKPIT_TAIL_BYTES: usize = 64 * 1024;
pub(crate) const COCKPIT_TAIL_PANES: usize = 16;
pub(crate) const COCKPIT_TAIL_LINES: usize = 15;
pub(crate) const COCKPIT_VIEW_INTERVAL: Duration = Duration::from_millis(300);
pub(crate) const COCKPIT_VIEW_HIDDEN_INTERVAL: Duration = Duration::from_secs(2);
pub(crate) const COCKPIT_MAX_VIEWS: usize = 4;
pub(crate) const COCKPIT_INPUT_FRAME_MAX_AGE: Duration = Duration::from_secs(3);
pub(crate) const COCKPIT_INPUT_FRAME_BYTES: usize = 1024;
pub(crate) const COCKPIT_INPUT_FRAMES_PER_SECOND: usize = 32;
pub(crate) const COCKPIT_PENDING_INPUT_BYTES: usize = 4096;
pub(crate) const COCKPIT_CONNECTIONS: usize = 32;
pub(crate) const COCKPIT_PREAUTH_CONNECTIONS: usize = 8;
pub(crate) const COCKPIT_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const COCKPIT_HEADER_BYTES: usize = 16 * 1024;
pub(crate) const COCKPIT_WS_MESSAGE_BYTES: usize = 8 * 1024;
pub(crate) const COCKPIT_GIT_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COCKPIT_GIT_PROBES_PER_POLL: usize = 8;
/// How long an association caller waits for its worker. Longer than
/// `COCKPIT_GIT_TIMEOUT`, which is also the worker's own deadline.
pub(crate) const COCKPIT_ASSOC_TIMEOUT: Duration = Duration::from_secs(3);
/// Association workers that may run at once, a stuck one included.
pub(crate) const COCKPIT_ASSOC_WORKERS: usize = 4;
/// Distinct projected Task paths an association poll stats at most.
pub(crate) const COCKPIT_ASSOC_STATS: usize = 1024;
/// Encoded bytes of one terminal's association detail.
pub(crate) const COCKPIT_TERMINAL_ASSOC_BYTES: usize = 16 * 1024;
pub(crate) const LAUNCH_CODE_TTL: Duration = Duration::from_secs(30);
pub(crate) const SESSION_ABSOLUTE: Duration = Duration::from_secs(12 * 60 * 60);
pub(crate) const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
pub(crate) const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const GRANT_IDLE: Duration = Duration::from_secs(30 * 60);
pub(crate) const GRANT_ABSOLUTE: Duration = Duration::from_secs(2 * 60 * 60);
pub(crate) const CANDIDATE_CODE_TTL: Duration = Duration::from_secs(10 * 60);
pub(crate) const COCKPIT_CANDIDATES: usize = 1024;
pub(crate) const COCKPIT_ISSUED_CANDIDATE_CODES: usize = 1 << 20;
pub(crate) const COCKPIT_BINDING_READ_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const COCKPIT_BINDING_REPLY_TIMEOUT: Duration = Duration::from_secs(75);
pub(crate) const GHOSTTY_FOCUS_MIN_INTERVAL: Duration = Duration::from_secs(1);
pub(crate) const GHOSTTY_SCRIPT_TIMEOUT: Duration = Duration::from_secs(45);
pub(crate) const COCKPIT_API_BODY_BYTES: usize = 16 * 1024;
pub(crate) const DELIVERY_RING: usize = 1024;
pub(crate) const TMUX_RESTRICTED_INPUT_BYTES: std::ops::RangeInclusive<u8> = 0..=0x7e;
// Each entry has a record in the qualified pin index of
// doc/verification/issue-120.md (design §18.3 B4: B1, B2, P-T1, P-T2,
// P-T4 to P-T9, P-T13). The tmux 3.8 entry uses the version-limited P-T2
// exception of B4 (owner-accepted unproduced `0:1`, issue-118.md).
pub(crate) const TMUX_PROVEN_VERSIONS: &[super::tmux::ProvenVersion] =
    &[super::tmux::ProvenVersion {
        client: "tmux 3.8",
        server: "3.8",
        restricted_input: false,
        limits_digest: "4b4c3de08ef28213e5888082883651c03f1d87ee8a6e3017cc98f817ff1f7d23",
    }];
// Server versions with a passing P-T14 record in doc/verification/issue-120.md.
pub(crate) const TMUX_LAST_OUTPUT_PROVEN_VERSIONS: &[&str] = &["3.8"];
// Each entry has a passing B3 and P-G1 to P-G7 record in doc/verification/issue-118.md.
pub(crate) const GHOSTTY_PROVEN_VERSIONS: &[&str] = &["1.4.0"];

// CLI issuances and live sessions can outlast their TCP connection.
pub(crate) const COCKPIT_LAUNCH_CODES: usize = 1024;
pub(crate) const COCKPIT_SESSIONS: usize = 1024;
pub(crate) const COCKPIT_FRAME_IDS: usize =
    (COCKPIT_INPUT_FRAME_MAX_AGE.as_millis() / COCKPIT_VIEW_INTERVAL.as_millis()) as usize + 1;
pub(crate) const COCKPIT_LOCAL_BYTES: usize = crate::cli::transport::REQUEST_BYTES;
pub(crate) const COCKPIT_SOCKET_PATH_BYTES: usize = 104;

/// The qualification harness and adapter use the same canonical name/value input.
/// Keep this available even in builds with terminal operations disabled.
#[allow(dead_code)]
pub(crate) fn limits_digest(restricted_input: bool) -> String {
    digest_of(&limits_inputs(restricted_input))
}

/// Hash `name=value` lines in order.
#[allow(dead_code)]
fn digest_of(inputs: &[(&'static str, String)]) -> String {
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    for (name, value) in inputs {
        digest.update(format!("{name}={value}\n"));
    }
    format!("{:x}", digest.finalize())
}

/// The canonical name/value input of the limits digest.
#[allow(dead_code)]
fn limits_inputs(restricted_input: bool) -> Vec<(&'static str, String)> {
    let mut inputs = Vec::new();
    macro_rules! values {
        ($($name:ident $(.$convert:ident())?),+ $(,)?) => {
            $(inputs.push((stringify!($name), $name $(.$convert())?.to_string()));)+
        };
    }
    values!(
        COCKPIT_INPUT_FRAME_BYTES,
        COCKPIT_INPUT_FRAMES_PER_SECOND,
        COCKPIT_FRAME_BYTES,
        COCKPIT_LIST_BYTES,
        COCKPIT_TAIL_BYTES,
        TMUX_COMMAND_TIMEOUT.as_nanos(),
        COCKPIT_WS_MESSAGE_BYTES,
        COCKPIT_VIEW_INTERVAL.as_nanos(),
        COCKPIT_VIEW_HIDDEN_INTERVAL.as_nanos(),
        COCKPIT_MAX_VIEWS,
        COCKPIT_INPUT_FRAME_MAX_AGE.as_nanos(),
        COCKPIT_PENDING_INPUT_BYTES,
        COCKPIT_ADMISSIONS,
        COCKPIT_TAIL_PANES,
        COCKPIT_TAIL_LINES,
        COCKPIT_OBSERVE_INTERVAL.as_nanos(),
        COCKPIT_OBSERVATION_TTL.as_nanos(),
        COCKPIT_ACTIVE_WINDOW.as_nanos(),
        COCKPIT_CONNECTIONS,
        COCKPIT_PREAUTH_CONNECTIONS,
        COCKPIT_HEADER_TIMEOUT.as_nanos(),
        COCKPIT_HEADER_BYTES,
        COCKPIT_API_BODY_BYTES,
        WS_AUTH_TIMEOUT.as_nanos(),
        LAUNCH_CODE_TTL.as_nanos(),
        SESSION_ABSOLUTE.as_nanos(),
        SESSION_IDLE.as_nanos(),
        GRANT_IDLE.as_nanos(),
        GRANT_ABSOLUTE.as_nanos(),
        DELIVERY_RING,
        COCKPIT_LAUNCH_CODES,
        COCKPIT_SESSIONS,
        COCKPIT_FRAME_IDS,
        COCKPIT_LOCAL_BYTES,
        COCKPIT_SOCKET_PATH_BYTES,
        COCKPIT_GIT_TIMEOUT.as_nanos(),
        COCKPIT_GIT_PROBES_PER_POLL,
        COCKPIT_ASSOC_TIMEOUT.as_nanos(),
        COCKPIT_ASSOC_WORKERS,
        COCKPIT_ASSOC_STATS,
        COCKPIT_TERMINAL_ASSOC_BYTES,
        GHOSTTY_FOCUS_MIN_INTERVAL.as_nanos(),
        CANDIDATE_CODE_TTL.as_nanos(),
        COCKPIT_PAGE_MAXIMUM,
        COCKPIT_KEY_BYTES,
        COCKPIT_PAGE_DECODE_BYTES,
        COCKPIT_PROJECT_BODY_BYTES,
        COCKPIT_GOAL_BODY_BYTES,
        COCKPIT_TASK_BODY_BYTES,
        COCKPIT_GOAL_TASKS,
        COCKPIT_PATH_BYTES,
        COCKPIT_NAME_BYTES,
        COCKPIT_BRANCH_BYTES,
        COCKPIT_PHASE_BYTES,
        COCKPIT_TITLE_BYTES,
        COCKPIT_ROOT_COMMITS,
        COCKPIT_DISCOVER_TIMEOUT.as_nanos(),
        COCKPIT_REQUEST_TIMEOUT.as_nanos(),
        COCKPIT_TIMEOUT_BACKOFF.as_nanos(),
        COCKPIT_SWEEP_INTERVAL.as_nanos(),
        COCKPIT_SWEEP_DEADLINE.as_nanos(),
        COCKPIT_SWEEP_REQUESTS,
        COCKPIT_SWEEP_BYTES,
        COCKPIT_PROJECTS,
        COCKPIT_GOALS_PER_PROJECT,
        COCKPIT_CACHE_GOALS,
        COCKPIT_CACHE_TASKS,
        COCKPIT_GENERATIONS,
        COCKPIT_HELD_PROJECTS,
        COCKPIT_HELD_GOALS,
        COCKPIT_HELD_TASKS,
        COCKPIT_SNAPSHOT_BYTES,
        COCKPIT_OVERVIEW_PAGE_BYTES,
        COCKPIT_SCOPE_RESTARTS_UNSTABLE,
    );
    inputs.push(("READ_PAGE_BYTES", crate::state::READ_PAGE_BYTES.to_string()));
    inputs.push((
        "TMUX_RESTRICTED_INPUT_BYTES",
        format!(
            "{:02x}-{:02x}",
            TMUX_RESTRICTED_INPUT_BYTES.start(),
            TMUX_RESTRICTED_INPUT_BYTES.end()
        ),
    ));
    inputs.push(("restricted_input", restricted_input.to_string()));
    inputs
}

#[cfg(test)]
mod tests {
    use super::*;

    // T-PROVEN mutation: omit a qualification-relevant limit from the digest.
    #[test]
    fn tmux_limits_digest_covers_the_pinned_client_bounds() {
        let inputs = limits_inputs(false);
        let relevant = [
            "COCKPIT_INPUT_FRAME_BYTES",
            "COCKPIT_INPUT_FRAMES_PER_SECOND",
            "COCKPIT_FRAME_BYTES",
            "COCKPIT_LIST_BYTES",
            "COCKPIT_TAIL_BYTES",
            "TMUX_COMMAND_TIMEOUT",
            "TMUX_RESTRICTED_INPUT_BYTES",
        ];
        for name in relevant {
            let mut changed = inputs.clone();
            let (.., value) = changed
                .iter_mut()
                .find(|(field, _)| *field == name)
                .unwrap();
            value.push('0');
            assert_ne!(digest_of(&changed), limits_digest(false), "{name}");
        }
    }

    // R5-M10 mutations: drop COCKPIT_WS_MESSAGE_BYTES from the digest input,
    // or reuse the digest of a build whose only change is that value.
    #[test]
    fn limits_digest_covers_the_websocket_message_limit() {
        for restricted_input in [false, true] {
            let inputs = limits_inputs(restricted_input);
            let current = COCKPIT_WS_MESSAGE_BYTES.to_string();
            let entries: Vec<_> = inputs
                .iter()
                .filter(|(name, _)| *name == "COCKPIT_WS_MESSAGE_BYTES")
                .collect();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].1, current);
            assert_eq!(limits_digest(restricted_input), digest_of(&inputs));
            let changed: Vec<_> = inputs
                .iter()
                .map(|(name, value)| {
                    let value = if *name == "COCKPIT_WS_MESSAGE_BYTES" {
                        (COCKPIT_WS_MESSAGE_BYTES + 1).to_string()
                    } else {
                        value.clone()
                    };
                    (*name, value)
                })
                .collect();
            assert_ne!(digest_of(&changed), limits_digest(restricted_input));
        }
        assert_ne!(limits_digest(false), limits_digest(true));
    }
}
