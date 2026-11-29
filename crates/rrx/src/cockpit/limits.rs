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
pub(crate) const LAUNCH_CODE_TTL: Duration = Duration::from_secs(30);
pub(crate) const SESSION_ABSOLUTE: Duration = Duration::from_secs(12 * 60 * 60);
pub(crate) const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
pub(crate) const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const GRANT_IDLE: Duration = Duration::from_secs(30 * 60);
pub(crate) const GRANT_ABSOLUTE: Duration = Duration::from_secs(2 * 60 * 60);
pub(crate) const CANDIDATE_CODE_TTL: Duration = Duration::from_secs(10 * 60);
pub(crate) const GHOSTTY_FOCUS_MIN_INTERVAL: Duration = Duration::from_secs(1);
pub(crate) const COCKPIT_API_BODY_BYTES: usize = 16 * 1024;
pub(crate) const DELIVERY_RING: usize = 1024;
pub(crate) const TMUX_RESTRICTED_INPUT_BYTES: std::ops::RangeInclusive<u8> = 0..=0x7e;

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
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    macro_rules! values {
        ($($name:ident $(.$convert:ident())?),+ $(,)?) => {
            $(digest.update(format!(concat!(stringify!($name), "={}\n"), $name $(.$convert())?));)+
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
    digest.update(format!(
        "READ_PAGE_BYTES={}\nTMUX_RESTRICTED_INPUT_BYTES={:02x}-{:02x}\nrestricted_input={restricted_input}\n",
        crate::state::READ_PAGE_BYTES,
        TMUX_RESTRICTED_INPUT_BYTES.start(),
        TMUX_RESTRICTED_INPUT_BYTES.end(),
    ));
    format!("{:x}", digest.finalize())
}
