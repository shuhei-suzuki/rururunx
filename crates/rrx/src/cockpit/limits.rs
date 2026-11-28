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
