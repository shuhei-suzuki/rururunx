mod accept;
#[allow(dead_code)]
pub(crate) mod ghostty;
// The terminal adapters (#120) still leave some tmux and Ghostty limits unused.
#[allow(dead_code)]
pub(crate) mod limits;
pub(crate) mod local_socket;
pub(crate) mod projection;
#[cfg(test)]
mod qualify;
pub(crate) mod server;
#[allow(dead_code)]
pub(crate) mod tmux;
