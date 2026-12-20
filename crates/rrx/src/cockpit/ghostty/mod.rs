mod adapter;
#[cfg(target_os = "macos")]
mod consent;
pub(crate) mod process;
pub(crate) mod scripts;

pub(crate) use adapter::Adapter;
#[cfg(test)]
pub(super) use adapter::tests::{FOCUSED, Fixture, LISTED, Pause};
pub(super) use adapter::{DiscoverRefusal, Discovery};
