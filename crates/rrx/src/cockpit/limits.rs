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

// Terminal adapters (tmux and Ghostty).
pub(crate) const TMUX_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
pub(crate) const COCKPIT_LIST_BYTES: usize = 1024 * 1024;
pub(crate) const COCKPIT_FRAME_BYTES: usize = 1024 * 1024;
pub(crate) const COCKPIT_TAIL_BYTES: usize = 64 * 1024;
pub(crate) const COCKPIT_INPUT_FRAME_BYTES: usize = 1024;
pub(crate) const COCKPIT_INPUT_FRAMES_PER_SECOND: usize = 32;
pub(crate) const TMUX_RESTRICTED_INPUT_BYTES: std::ops::RangeInclusive<u8> = 0..=0x7e;
pub(crate) const TMUX_PROVEN_VERSIONS: &[super::tmux::ProvenVersion] = &[];
pub(crate) const GHOSTTY_PROVEN_VERSIONS: &[&str] = &[];
pub(crate) const GHOSTTY_FOCUS_MIN_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(1);
