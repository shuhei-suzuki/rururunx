mod auth;
mod authority;
mod http;
mod listener;
mod ws;

#[cfg(test)]
pub(in crate::cockpit) mod outside;
#[cfg(test)]
mod tests;

use super::{
    ghostty::{self, DiscoverRefusal, Discovery},
    limits,
    projection::OverviewClient,
};
use serde::{Deserialize, Serialize};
use std::{fmt, future::Future, pin::Pin, str::FromStr, sync::Arc};
use uuid::Uuid;

pub(crate) use auth::{IssuedCode, SessionInfo};
pub(crate) use authority::{DeliveryResult, State};
pub(crate) use listener::Listener;

pub(crate) const BUILD_ID: &str = env!("RRX_COCKPIT_BUILD_ID");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Refusal {
    Unauthorized,
    Unavailable,
    TerminalDisabled,
    TargetStale,
    InputNotEligible,
    GrantRequired,
    FrameStale,
    Busy,
    Replayed,
    Revoked,
    InputBytesUnsupported,
    InvalidInput,
    RateLimited,
    TooLarge,
    SocketUnavailable,
    ClientUnsupported,
    UnsupportedVersion,
    ExcludedForeign,
    AdmissionExpired,
    NotAdmitted,
    NotRunning,
    AmbiguousInstances,
    AmbiguousTerminal,
    Unobservable,
    UnreadableCandidate,
    ConsentRequired,
}

/// Local-only identity for the currently admitted generation of a pane.
/// The adapter resolves its own opaque browser token to this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pane {
    pub(super) identity: TargetToken,
    pub(super) admission: Uuid,
    pub(super) restricted_input: bool,
}

/// Browser representation of an opaque terminal target digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TargetToken(pub(super) [u8; 32]);

impl FromStr for TargetToken {
    type Err = Refusal;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut digest = [0; 32];
        if text.len() != digest.len() * 2
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Refusal::TargetStale);
        }
        for (byte, hex) in digest.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            let digit = |n: u8| {
                if n.is_ascii_digit() {
                    n - b'0'
                } else {
                    n - b'a' + 10
                }
            };
            *byte = digit(hex[0]) << 4 | digit(hex[1]);
        }
        Ok(Self(digest))
    }
}

impl fmt::Display for TargetToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Serialize for TargetToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TargetToken {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|_| serde::de::Error::custom("invalid target token"))
    }
}

#[derive(Serialize)]
pub(super) struct Screen {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) cursor: Option<[u32; 2]>,
    pub(super) alternate_on: bool,
    pub(super) mode_on: bool,
    // The terminal backend supplies sanitized screen text.
    pub(super) cells: String,
}

pub(super) struct Capture {
    pub(super) pane: Pane,
    pub(super) screen: Screen,
}

pub(super) type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(super) trait DeliveryClient: Send {
    /// A result resolves after the child exits. A lost pipe is unknown.
    fn wait(&mut self) -> BackendFuture<'_, Outcome>;
    /// Cancel and confirm the child has stopped. The adapter must bound this.
    fn stop(self: Box<Self>) -> BackendFuture<'static, ()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "reason", rename_all = "snake_case")]
pub(super) enum Outcome {
    AcceptedByTmux,
    Refused(Refusal),
    Unknown,
}

pub(super) type StartDelivery<'a> =
    Box<dyn FnOnce() -> Result<Box<dyn DeliveryClient>, Refusal> + Send + 'a>;

trait TerminalBackend: Send + Sync {
    fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal>;
    fn capture(&self, pane: Pane) -> BackendFuture<'_, Result<Capture, Refusal>>;

    /// Prepare before taking the start gate. The returned operation commits
    /// its admission and synchronously starts at most one client.
    fn prepare_delivery<'a>(
        &'a self,
        pane: Pane,
        bytes: &'a [u8],
    ) -> Result<StartDelivery<'a>, Refusal>;

    fn ghostty_discover(&self, session: Uuid) -> Result<Discovery, DiscoverRefusal>;
    /// `live` is the session check the adapter repeats just before it
    /// starts the Focus child.
    fn ghostty_focus(
        &self,
        session: Uuid,
        token: TargetToken,
        live: &dyn Fn() -> bool,
    ) -> Result<(), Refusal>;
}

struct Disabled;

impl TerminalBackend for Disabled {
    fn resolve_pane(&self, _: TargetToken) -> Result<Pane, Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    fn capture(&self, _: Pane) -> BackendFuture<'_, Result<Capture, Refusal>> {
        Box::pin(async { Err(Refusal::TerminalDisabled) })
    }

    fn prepare_delivery<'a>(&'a self, _: Pane, _: &'a [u8]) -> Result<StartDelivery<'a>, Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    fn ghostty_discover(&self, _: Uuid) -> Result<Discovery, DiscoverRefusal> {
        Err(Refusal::TerminalDisabled.into())
    }

    fn ghostty_focus(&self, _: Uuid, _: TargetToken, _: &dyn Fn() -> bool) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }
}

struct Terminals {
    tmux: Option<Arc<super::tmux::Adapter>>,
    ghostty: Option<Arc<ghostty::Adapter<'static>>>,
}

impl TerminalBackend for Terminals {
    fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal> {
        self.tmux
            .as_ref()
            .ok_or(Refusal::TerminalDisabled)?
            .resolve_pane(token)
    }

    fn capture(&self, pane: Pane) -> BackendFuture<'_, Result<Capture, Refusal>> {
        match &self.tmux {
            Some(tmux) => Box::pin(tmux.capture(pane)),
            None => Disabled.capture(pane),
        }
    }

    fn prepare_delivery<'a>(
        &'a self,
        pane: Pane,
        bytes: &'a [u8],
    ) -> Result<StartDelivery<'a>, Refusal> {
        self.tmux
            .as_ref()
            .ok_or(Refusal::TerminalDisabled)?
            .prepare_input(pane, bytes)
    }

    fn ghostty_discover(&self, session: Uuid) -> Result<Discovery, DiscoverRefusal> {
        match &self.ghostty {
            Some(ghostty) => ghostty.discover(session),
            None => Disabled.ghostty_discover(session),
        }
    }

    fn ghostty_focus(
        &self,
        session: Uuid,
        token: TargetToken,
        live: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        match &self.ghostty {
            Some(ghostty) => ghostty.focus(session, token, live),
            None => Disabled.ghostty_focus(session, token, live),
        }
    }
}

struct Server {
    host: String,
    origin: String,
    state: Arc<State>,
    overview: OverviewClient,
}
