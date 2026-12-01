use super::template::{PaneIdentity, ServerGeneration};
use crate::{
    cockpit::server::TargetToken,
    runtime::control::{TerminalBindingTarget, TmuxServerGeneration},
};
use sha2::{Digest, Sha256};

impl ServerGeneration {
    pub(super) fn binding_generation(&self) -> TmuxServerGeneration {
        TmuxServerGeneration {
            socket_path: self.socket_path.clone(),
            server_pid: normalized_decimal(&self.server_pid).into(),
            start_time: normalized_decimal(&self.start_time).into(),
            version: self.version.clone(),
        }
    }
}

impl PaneIdentity {
    pub(super) fn binding_target(&self) -> TerminalBindingTarget {
        TerminalBindingTarget::Tmux {
            generation: self.generation.binding_generation(),
            session_id: format!("${}", normalized_decimal(&self.session_id[1..])),
            window_id: format!("@{}", normalized_decimal(&self.window_id[1..])),
            pane_id: format!("%{}", normalized_decimal(&self.pane_id[1..])),
            pane_pid: normalized_decimal(&self.pane_pid).into(),
        }
    }
}

fn normalized_decimal(value: &str) -> &str {
    let digits = value.trim_start_matches('0');
    if digits.is_empty() { "0" } else { digits }
}

pub(super) fn token(key: &[u8; 32], pane: &PaneIdentity) -> TargetToken {
    // RFC 2104 HMAC-SHA256 with a 32-byte process-local key.
    let mut inner = [0x36; 64];
    let mut outer = [0x5c; 64];
    for (i, byte) in key.iter().enumerate() {
        inner[i] ^= byte;
        outer[i] ^= byte;
    }
    let mut mac = Sha256::new();
    mac.update(inner);
    mac.update(b"rrx cockpit tmux pane v1\0");
    for field in [
        &pane.generation.socket_path,
        &pane.generation.server_pid,
        &pane.generation.start_time,
        &pane.generation.version,
        &pane.session_id,
        &pane.window_id,
        &pane.pane_id,
        &pane.pane_pid,
    ] {
        mac.update((field.len() as u64).to_be_bytes());
        mac.update(field.as_bytes());
    }
    let mac = mac.finalize();
    let mut hash = Sha256::new();
    hash.update(outer);
    hash.update(mac);
    TargetToken(hash.finalize().into())
}

pub(super) struct Row {
    pub identity: PaneIdentity,
    pub dead: bool,
    pub dead_status: Option<u32>,
    pub last_output: Option<u64>,
    pub session_created: u64,
    /// Whether the pane shows a mode screen (copy mode or another), not its
    /// program. `None` when tmux reported something other than a number.
    pub in_mode: Option<bool>,
    pub session: String,
    pub window: String,
    pub title: String,
    pub command: String,
    pub cwd: String,
}

fn tagged(id: &str, tag: char) -> Option<()> {
    number::<u32>(id.strip_prefix(tag)?).map(|_| ())
}

pub(super) fn number<T: std::str::FromStr>(field: &str) -> Option<T> {
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    field.parse().ok()
}

pub(super) fn flag(field: &str) -> Option<bool> {
    match field {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// `#{pane_in_mode}` is the number of modes the pane is in: any non-zero
/// number means it shows a mode screen.
pub(super) fn in_mode(field: &str) -> Option<bool> {
    number::<u64>(field).map(|modes| modes != 0)
}

fn optional_number<T: std::str::FromStr>(field: &str) -> Option<Option<T>> {
    if field.is_empty() {
        Some(None)
    } else {
        number(field).map(Some)
    }
}

impl Row {
    pub(super) fn parse(generation: &ServerGeneration, line: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(line).ok()?;
        let mut fields = text.split('\t');
        let [
            session_id,
            window_id,
            pane_id,
            pane_pid,
            dead,
            dead_status,
            last_output,
            created,
            in_mode,
            session,
            window,
            title,
            command,
            cwd,
        ] = std::array::from_fn(|_| fields.next());
        if fields.next().is_some() {
            return None;
        }
        let (session_id, window_id, pane_id, pane_pid) =
            (session_id?, window_id?, pane_id?, pane_pid?);
        tagged(session_id, '$')?;
        tagged(window_id, '@')?;
        tagged(pane_id, '%')?;
        number::<u32>(pane_pid)?;
        let (session, window, title, command, cwd) = (session?, window?, title?, command?, cwd?);
        if [session, window, title, command, cwd]
            .iter()
            .any(|s| s.chars().any(char::is_control))
        {
            return None;
        }
        Some(Self {
            identity: PaneIdentity {
                generation: generation.clone(),
                session_id: session_id.into(),
                window_id: window_id.into(),
                pane_id: pane_id.into(),
                pane_pid: pane_pid.into(),
            },
            dead: flag(dead?)?,
            dead_status: optional_number(dead_status?)?,
            last_output: optional_number(last_output?)?,
            session_created: number(created?)?,
            // A value that is not a number affects this pane only.
            in_mode: self::in_mode(in_mode?),
            session: session.into(),
            window: window.into(),
            title: title.into(),
            command: command.into(),
            cwd: cwd.into(),
        })
    }
}
