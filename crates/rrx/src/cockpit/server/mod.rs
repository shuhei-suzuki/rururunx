mod auth;
mod authority;
mod http;
mod listener;
mod ws;

#[cfg(test)]
mod tests;

use super::{limits, projection::OverviewClient};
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
}

/// Local-only identity for the currently admitted generation of a pane.
/// The adapter resolves its own opaque browser token to this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pane {
    identity: Uuid,
    admission: Uuid,
    restricted_input: bool,
}

/// Browser representation of an opaque terminal target digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TargetToken([u8; 32]);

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
        for (byte, hex) in digest.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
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
struct Screen {
    width: u32,
    height: u32,
    cursor: Option<[u32; 2]>,
    alternate_on: bool,
    mode_on: bool,
    // The terminal backend supplies sanitized screen text.
    cells: String,
}

struct Capture {
    pane: Pane,
    screen: Screen,
}

type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

trait DeliveryClient: Send {
    /// A result resolves after the child exits. A lost pipe is unknown.
    fn wait(&mut self) -> BackendFuture<'_, Outcome>;
    /// Cancel and confirm the child has stopped. The adapter must bound this.
    fn stop(self: Box<Self>) -> BackendFuture<'static, ()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "reason", rename_all = "snake_case")]
enum Outcome {
    AcceptedByTmux,
    Refused(Refusal),
    Unknown,
}

trait TerminalBackend: Send + Sync {
    fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal>;
    fn capture(&self, pane: Pane) -> BackendFuture<'_, Result<Capture, Refusal>>;

    /// Synchronously start exactly one client or refuse before starting one.
    /// Command preparation and filesystem checks belong outside this step.
    fn spawn_delivery(&self, pane: Pane, bytes: &[u8]) -> Result<Box<dyn DeliveryClient>, Refusal>;

    fn ghostty_discover(&self) -> Result<(), Refusal>;
    fn ghostty_focus(&self, token: TargetToken) -> Result<(), Refusal>;
}

struct Disabled;

impl TerminalBackend for Disabled {
    fn resolve_pane(&self, _: TargetToken) -> Result<Pane, Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    fn capture(&self, _: Pane) -> BackendFuture<'_, Result<Capture, Refusal>> {
        Box::pin(async { Err(Refusal::TerminalDisabled) })
    }

    fn spawn_delivery(&self, _: Pane, _: &[u8]) -> Result<Box<dyn DeliveryClient>, Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    fn ghostty_discover(&self) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    fn ghostty_focus(&self, _: TargetToken) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }
}

struct Server {
    host: String,
    origin: String,
    state: Arc<State>,
    overview: OverviewClient,
}
