//! The sole product process boundary for tmux clients.
use super::template::Invocation;
use crate::cockpit::limits::TMUX_COMMAND_TIMEOUT;
use std::{future::Future, io, os::unix::fs::MetadataExt, pin::Pin, process::Stdio};
use tokio::{
    io::AsyncReadExt,
    process::{Child, ChildStdout, Command},
    sync::oneshot,
    task::JoinHandle,
    time::{self, Instant},
};

pub(in crate::cockpit) const TMUX: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64"))
{
    "/opt/homebrew/bin/tmux"
} else if cfg!(target_os = "macos") {
    "/usr/local/bin/tmux"
} else {
    "/usr/bin/tmux"
};

pub(super) type FutureOf<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(super) enum Request<'a> {
    Version,
    Command(&'a Invocation),
}

#[derive(Debug)]
pub(super) enum Failure {
    Unavailable,
    TooLarge,
}

pub(super) struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
}

pub(super) trait Client: Send {
    fn wait(&mut self) -> FutureOf<'_, Result<Output, Failure>>;
    fn stop(&mut self) -> FutureOf<'_, ()>;
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Executable {
    inode: (u64, u64),
    changed: (i64, i64),
    modified: (i64, i64),
    size: u64,
}

pub(super) trait Spawner: Send + Sync {
    fn executable(&self) -> io::Result<Option<Executable>>;
    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>>;
}

pub(super) struct System;

fn command(request: Request<'_>) -> (Command, usize) {
    let mut command = Command::new(TMUX);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let limit = match request {
        Request::Version => {
            command.arg("-V");
            4096
        }
        Request::Command(invocation) => {
            command.args(invocation.argv());
            invocation.stdout_limit
        }
    };
    (command, limit)
}

impl Spawner for System {
    fn executable(&self) -> io::Result<Option<Executable>> {
        let metadata = std::fs::metadata(TMUX)?;
        if !metadata.is_file() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(Some(Executable {
            inode: (metadata.dev(), metadata.ino()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            size: metadata.len(),
        }))
    }

    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>> {
        let (command, limit) = command(request);
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        let mut child = rrx_spawn_hygiene::spawn_tokio(command)?;
        let stdout = child.stdout.take().expect("piped tmux stdout");
        Ok(Box::new(Process {
            child,
            stdout,
            limit,
            deadline,
        }))
    }
}

struct Process {
    child: Child,
    stdout: ChildStdout,
    limit: usize,
    deadline: Instant,
}

impl Client for Process {
    fn wait(&mut self) -> FutureOf<'_, Result<Output, Failure>> {
        Box::pin(async {
            time::timeout_at(self.deadline, async {
                let mut stdout = Vec::new();
                (&mut self.stdout)
                    .take(self.limit as u64 + 1)
                    .read_to_end(&mut stdout)
                    .await
                    .map_err(|_| Failure::Unavailable)?;
                if stdout.len() > self.limit {
                    return Err(Failure::TooLarge);
                }
                let status = self.child.wait().await.map_err(|_| Failure::Unavailable)?;
                Ok(Output {
                    success: status.success(),
                    stdout,
                })
            })
            .await
            .unwrap_or(Err(Failure::Unavailable))
        })
    }

    fn stop(&mut self) -> FutureOf<'_, ()> {
        Box::pin(async {
            // Only the one-shot client is signalled. Wait for it before
            // reporting completion or releasing an admission's flight.
            let _ = self.child.start_kill();
            let _ = self.child.wait().await;
        })
    }
}

/// Stands in for a client whose spawn returned an error after the command
/// was committed. Its result is lost, so the reply is unknown.
pub(super) struct Unowned;

impl Client for Unowned {
    fn wait(&mut self) -> FutureOf<'_, Result<Output, Failure>> {
        Box::pin(async { Err(Failure::Unavailable) })
    }

    fn stop(&mut self) -> FutureOf<'_, ()> {
        Box::pin(async {})
    }
}

pub(super) struct Running<T> {
    cancel: Option<oneshot::Sender<()>>,
    result: JoinHandle<T>,
}

impl<T: Send + 'static> Running<T> {
    pub(super) fn new(
        mut child: Box<dyn Client>,
        finish: impl FnOnce(Result<Output, Failure>) -> T + Send + 'static,
    ) -> Self {
        let (cancel, mut cancelled) = oneshot::channel();
        let result = tokio::spawn(async move {
            let outcome = tokio::select! {
                biased;
                _ = &mut cancelled => Err(Failure::Unavailable),
                result = child.wait() => result,
            };
            if outcome.is_err() {
                child.stop().await;
            }
            finish(outcome)
        });
        Self {
            cancel: Some(cancel),
            result,
        }
    }

    pub(super) async fn wait(&mut self) -> Option<T> {
        (&mut self.result).await.ok()
    }

    pub(super) async fn stop(mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
        let _ = self.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cockpit::tmux::template::{Nonce, Template};
    use std::{collections::BTreeMap, ffi::OsStr};

    // T-TMUX-ENV mutation: omit env_clear or add a third child variable.
    #[test]
    fn t_tmux_env() {
        let invocation = Template::FirstContact("/tmp/tmux-12/s")
            .build(&Nonce::random())
            .unwrap();
        for request in [Request::Version, Request::Command(&invocation)] {
            let (command, _) = command(request);
            let command = command.as_std();
            assert_eq!(command.get_program(), OsStr::new(TMUX));
            assert_eq!(
                command.get_envs().collect::<BTreeMap<_, _>>(),
                BTreeMap::from([
                    (OsStr::new("LANG"), Some(OsStr::new("en_US.UTF-8"))),
                    (OsStr::new("PATH"), Some(OsStr::new("/usr/bin:/bin"))),
                ])
            );
            // get_envs alone cannot distinguish inheritance from env_clear.
            assert!(format!("{command:?}").starts_with("env -i "));
        }
    }
}
