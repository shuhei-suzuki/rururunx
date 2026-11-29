pub(crate) mod template;

use super::limits::*;
use sha2::{Digest, Sha256};

pub(crate) struct ProvenVersion {
    pub client: &'static str,
    pub server: &'static str,
    pub restricted_input: bool,
    pub limits_digest: &'static str,
}

pub(crate) fn limits_digest(restricted_input: bool) -> String {
    let values = format!(
        "COCKPIT_INPUT_FRAME_BYTES={COCKPIT_INPUT_FRAME_BYTES}\n\
         COCKPIT_INPUT_FRAMES_PER_SECOND={COCKPIT_INPUT_FRAMES_PER_SECOND}\n\
         COCKPIT_FRAME_BYTES={COCKPIT_FRAME_BYTES}\n\
         COCKPIT_LIST_BYTES={COCKPIT_LIST_BYTES}\n\
         COCKPIT_TAIL_BYTES={COCKPIT_TAIL_BYTES}\n\
         TMUX_COMMAND_TIMEOUT_NS={}\nTMUX_RESTRICTED_INPUT_BYTES={:02x}-{:02x}\n\
         restricted_input={restricted_input}\n",
        TMUX_COMMAND_TIMEOUT.as_nanos(),
        TMUX_RESTRICTED_INPUT_BYTES.start(),
        TMUX_RESTRICTED_INPUT_BYTES.end(),
    );
    format!("{:x}", Sha256::digest(values))
}
