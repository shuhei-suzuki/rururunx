//! The sole product process boundary for tmux clients.
//!
//! Clients start through std's spawn. std reaps a child whose exec failed
//! before it returns the error, so a launch error means that no process ran
//! and nothing reached tmux. A launched child is always owned by a collector
//! that reads its bounded output and waits for its exit on a blocking
//! thread; at the deadline or on stop it kills the child first. A client
//! reports its end only after that wait.
use super::template::Invocation;
use crate::cockpit::limits::TMUX_COMMAND_TIMEOUT;
use std::{
    fs::File,
    future::Future,
    io::{self, Read},
    os::{fd::OwnedFd, unix::fs::MetadataExt},
    pin::Pin,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::oneshot, task::JoinHandle};

pub(in crate::cockpit) const TMUX: &str = if cfg!(all(target_os = "macos", target_arch = "aarch64"))
{
    "/opt/homebrew/bin/tmux"
} else if cfg!(target_os = "macos") {
    "/usr/local/bin/tmux"
} else {
    "/usr/bin/tmux"
};

/// How often a collector looks at its pipe, its child and its stop flag.
const POLL: Duration = Duration::from_millis(5);

pub(super) type FutureOf<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub(super) enum Request<'a> {
    Version,
    Command(&'a Invocation),
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::cockpit) enum Failure {
    Unavailable,
    TooLarge,
}

#[derive(Debug)]
pub(in crate::cockpit) struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// A launched client. `wait` and `stop` return only after the client's
/// process has exited and been waited for.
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
    /// An error means that no client process was started.
    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>>;
}

pub(super) struct System;

fn base_command() -> Command {
    let mut command = Command::new(TMUX);
    command
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn command(request: Request<'_>) -> (Command, usize) {
    let mut command = base_command();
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
        Ok(Box::new(Process::launch(command, limit)?))
    }
}

/// Why `gather` gave up before the child's exit, recorded where it decided.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cause {
    /// It saw the stop flag set, with the deadline not yet reached.
    Stop,
    /// It saw the deadline reached.
    Deadline,
    /// The output was too large, or reading or waiting failed.
    Other,
}

/// A collection with how it ended: the result, why gathering gave up (if
/// it did), and the child's exit status if waiting for it succeeded.
type Traced = (Result<Output, Failure>, Option<Cause>, Option<ExitStatus>);

/// Why a probed collector killed its child (test only).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::cockpit) enum Kill {
    /// The collector saw its stop flag before its deadline.
    Stop,
    /// The collector saw its deadline reached.
    Deadline,
    /// The output was too large, or reading or waiting failed.
    Other,
}

/// How a probed collector ended: the kill cause, if it killed the child;
/// the instant waiting for the child succeeded and the signal that ended
/// it, if waiting succeeded; and whether the probe had asked for the stop
/// by then (test only).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::cockpit) struct Ending {
    pub kill: Option<Kill>,
    pub reaped: Option<Instant>,
    pub signal: Option<i32>,
    pub requested: bool,
}

#[cfg(test)]
impl Ending {
    /// The collector chose the stop the probe asked for, and the child
    /// was reaped ended by `SIGKILL`.
    pub(in crate::cockpit) fn stopped_by_probe(&self) -> bool {
        self.kill == Some(Kill::Stop)
            && self.requested
            && self.reaped.is_some()
            && self.signal == Some(rustix::process::Signal::KILL.as_raw())
    }
}

/// A handle on one product collector (test only): it can set the
/// collector's stop flag and read how the collector ended.
#[cfg(test)]
#[derive(Clone)]
pub(in crate::cockpit) struct Probe {
    flag: Arc<AtomicBool>,
    requested: Arc<AtomicBool>,
    ending: Arc<std::sync::Mutex<Option<Ending>>>,
}

#[cfg(test)]
impl Probe {
    /// Sets the flag the product also sets, and marks the request as the
    /// probe's own only if the probe set it first: a stop the product asked
    /// for earlier keeps its origin. Marking after setting can only miss
    /// the probe's own stop (the run then fails), never claim another's.
    pub(in crate::cockpit) fn stop(&self) {
        if self
            .flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.requested.store(true, Ordering::SeqCst);
        }
    }

    pub(in crate::cockpit) fn ending(&self) -> Option<Ending> {
        *self.ending.lock().expect("probe mutex")
    }
}

#[cfg(test)]
impl System {
    /// Launches `argv` exactly as `spawn` launches a product invocation, and
    /// returns a probe on its collector.
    pub(super) fn spawn_probed(
        argv: &[String],
        limit: usize,
    ) -> io::Result<(Box<dyn Client>, Probe)> {
        let mut command = base_command();
        command.args(argv);
        let (process, probe) = Process::launch_probed(command, limit)?;
        Ok((Box::new(process), probe))
    }
}

/// A started child that is always waited for: by `collect`, or, when it is
/// dropped uncollected (a panic, or a blocking task that never ran), by
/// killing it and waiting on the dropping thread.
pub(in crate::cockpit) struct Owned {
    child: Option<Child>,
    stdout: Option<OwnedFd>,
}

impl Owned {
    /// Starts `command` with its stdout on a new pipe.
    pub(in crate::cockpit) fn piped(mut command: Command) -> io::Result<Self> {
        command.stdout(Stdio::piped());
        let mut child = rrx_spawn_hygiene::spawn_std(command)?;
        let stdout = child.stdout.take().map(OwnedFd::from);
        Ok(Self {
            child: Some(child),
            stdout,
        })
    }

    /// Starts `command` with its stdout and stderr on one new pipe.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn merged(mut command: Command) -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        command.stdout(writer.try_clone()?).stderr(writer);
        // The command, and with it the parent's write ends, is consumed here.
        let child = rrx_spawn_hygiene::spawn_std(command)?;
        Ok(Self {
            child: Some(child),
            stdout: Some(reader.into()),
        })
    }

    #[cfg(test)]
    fn id(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }

    /// Reads at most `limit` output bytes and waits for the exit on the
    /// calling thread, until `deadline` or until `stop` is set. On any
    /// failure the child is killed first. Either way the child has exited
    /// and been waited for when this returns.
    pub(in crate::cockpit) fn collect(
        self,
        limit: usize,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Output, Failure> {
        self.collect_traced(limit, deadline, stop).0
    }

    /// `collect`, also reporting why gathering gave up and whether the wait
    /// for the child succeeded.
    fn collect_traced(mut self, limit: usize, deadline: Instant, stop: &AtomicBool) -> Traced {
        let Some(mut child) = self.child.take() else {
            return (Err(Failure::Unavailable), None, None);
        };
        let gathered = match self.stdout.take() {
            Some(stdout) => gather(&mut child, File::from(stdout), limit, deadline, stop),
            None => Err((Failure::Unavailable, Cause::Other)),
        };
        if gathered.is_err() {
            let _ = child.kill();
        }
        // After a successful gather the status is already reaped and cached.
        let status = child.wait();
        let reaped = status.as_ref().ok().copied();
        let cause = gathered.as_ref().err().map(|(_, cause)| *cause);
        let result = match (gathered, status) {
            (Err((failure, _)), _) => Err(failure),
            (Ok(_), Err(_)) => Err(Failure::Unavailable),
            (Ok((stdout, _)), Ok(status)) => Ok(Output {
                success: status.success(),
                stdout,
            }),
        };
        (result, cause, reaped)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn gather(
    child: &mut Child,
    mut stdout: File,
    limit: usize,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(Vec<u8>, ExitStatus), (Failure, Cause)> {
    const OTHER: (Failure, Cause) = (Failure::Unavailable, Cause::Other);
    let flags = rustix::fs::fcntl_getfl(&stdout).map_err(|_| OTHER)?;
    rustix::fs::fcntl_setfl(&stdout, flags | rustix::fs::OFlags::NONBLOCK).map_err(|_| OTHER)?;
    let mut out = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut open = true;
    loop {
        if Instant::now() >= deadline {
            return Err((Failure::Unavailable, Cause::Deadline));
        }
        if stop.load(Ordering::SeqCst) {
            return Err((Failure::Unavailable, Cause::Stop));
        }
        if open {
            // Read at most one byte past the limit: enough to know the
            // output is too large without holding more than limit + 1.
            let want = (limit + 1 - out.len()).min(chunk.len());
            match stdout.read(&mut chunk[..want]) {
                Ok(0) => open = false,
                Ok(read) => {
                    // The byte past the limit only signals the overflow; it
                    // is never kept.
                    if out.len() + read > limit {
                        return Err((Failure::TooLarge, Cause::Other));
                    }
                    out.extend_from_slice(&chunk[..read]);
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return Err(OTHER),
            }
        }
        if !open {
            match child.try_wait() {
                Ok(Some(status)) => return Ok((out, status)),
                Ok(None) => {}
                Err(_) => return Err(OTHER),
            }
        }
        std::thread::sleep(POLL);
    }
}

/// A tmux client whose collector runs on the blocking pool from its launch.
struct Process {
    stop: Arc<AtomicBool>,
    job: Option<JoinHandle<Result<Output, Failure>>>,
}

impl Process {
    fn launch(command: Command, limit: usize) -> io::Result<Self> {
        Self::start(command, limit, |(result, _, _)| result)
    }

    /// The one launch: deadline, child, stop flag and collector. `done`
    /// sees how the collection ended, on the collector's thread.
    fn start(
        command: Command,
        limit: usize,
        done: impl FnOnce(Traced) -> Result<Output, Failure> + Send + 'static,
    ) -> io::Result<Self> {
        // Checked before the launch: after it the child must be collected.
        let runtime = Handle::try_current().map_err(io::Error::other)?;
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        let child = Owned::piped(command)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let job =
            runtime.spawn_blocking(move || done(child.collect_traced(limit, deadline, &flag)));
        Ok(Self {
            stop,
            job: Some(job),
        })
    }

    /// `launch` with a probe on its collector: the kill cause the collector
    /// decided, and the instant its wait for the child succeeded.
    #[cfg(test)]
    fn launch_probed(command: Command, limit: usize) -> io::Result<(Self, Probe)> {
        use std::os::unix::process::ExitStatusExt;
        let ending = Arc::new(std::sync::Mutex::new(None));
        let requested = Arc::new(AtomicBool::new(false));
        let (recorded, asked) = (ending.clone(), requested.clone());
        let process = Self::start(command, limit, move |(result, cause, status)| {
            let kill = cause.map(|cause| match cause {
                Cause::Stop => Kill::Stop,
                Cause::Deadline => Kill::Deadline,
                Cause::Other => Kill::Other,
            });
            *recorded.lock().expect("probe mutex") = Some(Ending {
                kill,
                reaped: status.map(|_| Instant::now()),
                signal: status.and_then(|status| status.signal()),
                requested: asked.load(Ordering::SeqCst),
            });
            result
        })?;
        let probe = Probe {
            flag: process.stop.clone(),
            requested,
            ending,
        };
        Ok((process, probe))
    }
}

impl Client for Process {
    fn wait(&mut self) -> FutureOf<'_, Result<Output, Failure>> {
        Box::pin(async {
            let Some(job) = self.job.as_mut() else {
                return Err(Failure::Unavailable);
            };
            // A cancelled wait leaves the job for `stop`.
            let result = job.await.unwrap_or(Err(Failure::Unavailable));
            self.job = None;
            result
        })
    }

    fn stop(&mut self) -> FutureOf<'_, ()> {
        Box::pin(async {
            // The collector kills the client at its next look and waits for
            // it. Wait for the collector before reporting completion or
            // releasing an admission's flight.
            self.stop.store(true, Ordering::SeqCst);
            if let Some(job) = self.job.take() {
                let _ = job.await;
            }
        })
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

    // T-TMUX-ENV mutations: inherit cwd, omit env_clear or add a third child variable.
    #[test]
    fn t_tmux_env() {
        let invocation = Template::FirstContact("/tmp/tmux-12/s")
            .build(&Nonce::random())
            .unwrap();
        for request in [Request::Version, Request::Command(&invocation)] {
            let (command, _) = command(request);
            assert_eq!(command.get_program(), OsStr::new(TMUX));
            assert_eq!(command.get_current_dir(), Some(std::path::Path::new("/")));
            assert_eq!(
                command.get_envs().collect::<BTreeMap<_, _>>(),
                BTreeMap::from([
                    (OsStr::new("LANG"), Some(OsStr::new("en_US.UTF-8"))),
                    (OsStr::new("PATH"), Some(OsStr::new("/usr/bin:/bin"))),
                ])
            );
            // get_envs alone cannot distinguish inheritance from env_clear.
            assert!(format!("{command:?}").contains("env -i "));
        }
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Whether `pid` names no process, not even an unreaped one.
    fn reaped(pid: u32) -> bool {
        let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
        rustix::process::test_kill_process(pid).is_err()
    }

    // T-SPAWN mutations: skip the kill at the deadline, the stop flag or the
    // output bound, or return before waiting for the killed child.
    #[test]
    fn t_spawn_collect_bounds_kills_and_waits() {
        let never = AtomicBool::new(false);
        let soon = || Instant::now() + Duration::from_secs(5);

        let child = Owned::piped(shell("printf done")).unwrap();
        let output = child.collect(16, soon(), &never).unwrap();
        assert!(output.success);
        assert_eq!(output.stdout, b"done");

        let child = Owned::piped(shell("exec /bin/sleep 30")).unwrap();
        let pid = child.id();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(200);
        assert_eq!(
            child.collect(16, deadline, &never).err(),
            Some(Failure::Unavailable)
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(reaped(pid));

        let child = Owned::piped(shell("exec /bin/sleep 30")).unwrap();
        let pid = child.id();
        let stopped = AtomicBool::new(true);
        assert_eq!(
            child.collect(16, soon(), &stopped).err(),
            Some(Failure::Unavailable)
        );
        assert!(reaped(pid));

        let child = Owned::piped(shell("exec /usr/bin/yes")).unwrap();
        let pid = child.id();
        assert_eq!(
            child.collect(4096, soon(), &never).err(),
            Some(Failure::TooLarge)
        );
        assert!(reaped(pid));

        // A child that closes its output but keeps running is still killed
        // at the deadline and waited for.
        let child = Owned::piped(shell("exec /bin/sleep 30 >&-")).unwrap();
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_millis(200);
        assert_eq!(
            child.collect(16, deadline, &never).err(),
            Some(Failure::Unavailable)
        );
        assert!(reaped(pid));

        let child = Owned::piped(shell("exec /bin/sleep 30")).unwrap();
        let pid = child.id();
        drop(child);
        assert!(reaped(pid));
    }

    // T-SPAWN mutation: send stderr elsewhere than the merged pipe.
    #[test]
    fn t_spawn_merged_reads_both_streams() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "echo out; echo err >&2"])
            .env_clear()
            .stdin(Stdio::null());
        let output = Owned::merged(command)
            .unwrap()
            .collect(
                64,
                Instant::now() + Duration::from_secs(5),
                &AtomicBool::new(false),
            )
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("out\n") && text.contains("err\n"), "{text:?}");
    }

    // T-SPAWN mutations: report a stopped client before its collector ends,
    // or let the collector outlive the stop.
    #[tokio::test]
    async fn t_spawn_stop_returns_after_the_child_is_waited_for() {
        let process = Process::launch(shell("exec /bin/sleep 30"), 16).unwrap();
        let started = Instant::now();
        let running = Running::new(Box::new(process), |output| output);
        running.stop().await;
        assert!(started.elapsed() < Duration::from_secs(5));

        let mut process = Process::launch(shell("printf ok"), 16).unwrap();
        let output = process.wait().await.unwrap();
        assert_eq!(output.stdout, b"ok");
        assert!(process.job.is_none());
    }

    /// A probe reports the kill cause the collector decided, and the reap.
    // Mutations: classify any failure seen after a stop request as `Stop`;
    // report `Stop` for a child that exited by itself.
    #[tokio::test]
    async fn t_spawn_probe_reports_stop_and_reap() {
        let (mut process, probe) = Process::launch_probed(shell("exec /bin/sleep 30"), 16).unwrap();
        let stopped = Instant::now();
        probe.stop();
        assert_eq!(process.wait().await.err(), Some(Failure::Unavailable));
        let ending = probe.ending().unwrap();
        assert_eq!(ending.kill, Some(Kill::Stop));
        assert!(ending.reaped.is_some_and(|reaped| reaped >= stopped));
        assert!(ending.stopped_by_probe());

        let (mut process, probe) = Process::launch_probed(shell("printf ok"), 16).unwrap();
        assert!(process.wait().await.unwrap().success);
        let ending = probe.ending().unwrap();
        assert_eq!((ending.kill, ending.signal), (None, None));
        assert!(ending.reaped.is_some() && !ending.stopped_by_probe());

        // The product's own stop sets the same flag: not the probe's stop,
        // even when the probe asks too before the collector records.
        let (mut process, probe) = Process::launch_probed(shell("exec /bin/sleep 30"), 16).unwrap();
        process.stop.store(true, Ordering::SeqCst);
        probe.stop();
        assert!(!probe.requested.load(Ordering::SeqCst));
        process.stop().await;
        let ending = probe.ending().unwrap();
        assert_eq!(ending.kill, Some(Kill::Stop));
        assert!(!ending.requested && !ending.stopped_by_probe());

        // Too much output: the collector kills the child for that reason.
        let (mut process, probe) =
            Process::launch_probed(shell("printf 0123456789; exec /bin/sleep 30"), 4).unwrap();
        assert_eq!(process.wait().await.err(), Some(Failure::TooLarge));
        let ending = probe.ending().unwrap();
        assert_eq!(ending.kill, Some(Kill::Other));
        assert!(!ending.stopped_by_probe());
    }
}
