mod adapter;
#[cfg(target_os = "macos")]
mod consent;
pub(crate) mod process;
pub(crate) mod scripts;

pub(crate) use adapter::Adapter;
pub(super) use adapter::{DiscoverRefusal, Discovery};
