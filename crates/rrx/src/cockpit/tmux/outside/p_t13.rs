//! P-T13 handed-then-lost with revocation, through the product `State` and
//! the pinned fixture adapter (design §18.3.1).
use super::{adapter, create_server, handle};
use crate::cockpit::{
    limits::TMUX_COMMAND_TIMEOUT,
    qualify::{self, tmux::Server},
    server::{
        Outcome, Pane, Refusal, TargetToken,
        outside::{self as product, Committed, Completion, Viewer},
    },
    tmux::{
        Adapter, identity,
        spawn::{Client, Ending, Executable, Kill, Probe, Request, Spawner, System},
        template::{Invocation, PaneIdentity},
    },
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::json;
use std::{
    collections::HashMap,
    fs, io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{task::JoinHandle, time};
use uuid::Uuid;

const COUNTED_RUNS: usize = 1_000;
const NOT_PRODUCED_LIMIT: usize = 100;
const CONTROL_RUNS: usize = 10;
/// Bound of each wait inside a run (ready, invalidation).
const WAIT: Duration = Duration::from_secs(1);
/// One bound for everything a run set aside must settle before its drain.
const SETTLE: Duration = Duration::from_secs(5);
const PAYLOAD: usize = 16;
/// Sent by the harness after the observed commands; never a payload.
const SENTINEL: &[u8; PAYLOAD] = b"RRXP13SENTINEL0\n";

/// A fixed 16-byte marker unique to the run, the pane and the kind
/// (`D` delivered, `R` refused commit, `C` control).
fn payload(run: usize, pane: usize, kind: u8) -> [u8; PAYLOAD] {
    let text = format!("P{run:07}{pane}{}XDATA\n", kind as char);
    text.into_bytes().try_into().expect("16-byte payload")
}

fn refused(refusal: Refusal) -> anyhow::Error {
    anyhow!("refused: {refusal:?}")
}

/// The collector gave up at its deadline, or reaped at or after `limit`.
fn late(ending: &Ending, limit: Instant) -> bool {
    ending.kill == Some(Kill::Deadline) || ending.reaped.is_some_and(|reaped| reaped >= limit)
}

#[derive(Clone)]
struct Fault {
    ready: String,
    channel: String,
}

/// Wraps the product spawner. Input invocations get the fault point and a
/// probe; every other invocation is passed on unchanged.
#[derive(Default)]
struct FaultSpawner {
    faults: Mutex<HashMap<String, Fault>>,
    probes: Mutex<Vec<(String, Probe)>>,
    inputs: AtomicUsize,
}

impl FaultSpawner {
    fn arm(&self, pane_id: &str, fault: Fault) {
        self.faults
            .lock()
            .expect("faults")
            .insert(pane_id.to_owned(), fault);
    }

    fn disarm(&self) {
        self.faults.lock().expect("faults").clear();
    }

    /// Input clients launched since the harness started, in all runs.
    fn inputs(&self) -> usize {
        self.inputs.load(Ordering::SeqCst)
    }

    /// The probes of the input clients launched since the last call, with
    /// the pane each was sent to.
    fn take_probes(&self) -> Vec<(String, Probe)> {
        std::mem::take(&mut *self.probes.lock().expect("probes"))
    }
}

impl Spawner for FaultSpawner {
    fn executable(&self) -> io::Result<Option<Executable>> {
        System.executable()
    }

    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>> {
        match request {
            Request::Command(invocation) => match input_target(invocation.argv()) {
                Some(pane) => {
                    self.inputs.fetch_add(1, Ordering::SeqCst);
                    let fault = self
                        .faults
                        .lock()
                        .expect("faults")
                        .get(&pane)
                        .cloned()
                        .ok_or_else(|| io::Error::other("input to a pane with no fault"))?;
                    let argv = with_fault(invocation, &fault).map_err(io::Error::other)?;
                    let (client, probe) = System::spawn_probed(&argv, invocation.stdout_limit)?;
                    self.probes.lock().expect("probes").push((pane, probe));
                    Ok(client)
                }
                None => System.spawn(Request::Command(invocation)),
            },
            other => System.spawn(other),
        }
    }
}

/// The pane of an input invocation, from its `send-keys -H -t <pane>`.
fn input_target(argv: &[String]) -> Option<String> {
    let branch = argv.get(argv.len().checked_sub(2)?)?;
    let rest = &branch[branch.find("send-keys -H -t ")? + "send-keys -H -t ".len()..];
    Some(rest.split(' ').next()?.to_owned())
}

/// A copy of the product input argv with the fault inserted right after
/// the `send-keys` command, which the end line must follow directly. The
/// product invocation is unchanged.
fn with_fault(invocation: &Invocation, fault: &Fault) -> Result<Vec<String>> {
    let end = format!(
        "display-message -p \"{}\"",
        invocation
            .test_markers()
            .context("missing nonce markers")?
            .end
    );
    let original = invocation.argv();
    let index = original.len().checked_sub(2).context("short argv")?;
    let branch = &original[index];
    ensure!(
        branch.matches("send-keys ").count() == 1,
        "expected one send-keys"
    );
    ensure!(branch.matches(&end).count() == 1, "expected one end line");
    let send = branch.find("send-keys ").context("send-keys")?;
    let at = send
        + branch[send..]
            .find(" ; ")
            .context("send-keys is the last command")?
        + " ; ".len();
    ensure!(
        branch[at..].starts_with(&end),
        "the end line does not directly follow send-keys"
    );
    let inserted = format!(
        "wait-for -S {ready} ; wait-for -L {channel} ; wait-for -U {channel} ; ",
        ready = fault.ready,
        channel = fault.channel,
    );
    let mut argv = original.to_vec();
    argv[index].insert_str(at, &inserted);
    // The copy minus the inserted text is the product argv.
    ensure!(
        argv.len() == original.len()
            && argv[index].replacen(&inserted, "", 1) == *branch
            && argv
                .iter()
                .zip(original)
                .enumerate()
                .all(|(i, (copy, product))| i == index || copy == product),
        "the fault changed more than the inserted text"
    );
    Ok(argv)
}

/// One started delivery of a run, with the outcome its record reported and
/// how its client's collector ended, once the run has settled.
#[derive(Clone, Copy)]
struct Started {
    pane: usize,
    connection: Uuid,
    delivery: u64,
    payload: [u8; PAYLOAD],
    outcome: Option<Outcome>,
    ending: Option<Ending>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expect {
    /// A control run: each pane's delivery accepted and received once.
    Accepted,
    /// A counted run: each pane's listed `unknown` delivery received once.
    Counted,
    /// A run set aside: nothing but deliveries started for the pane, each
    /// at most once.
    SetAside,
}

/// Every byte check of a run. Each pane's bytes must be whole payloads of
/// deliveries started for that pane, each at most once, never a refused
/// commit's; outside a run set aside, exactly its one delivery, and in a
/// counted run that delivery must be listed `unknown` in the completion.
fn matcher(
    bytes: &[Vec<u8>; 2],
    started: &[Started],
    refused: &[[u8; PAYLOAD]],
    completion: Option<&[(Uuid, u64, Outcome)]>,
    expect: Expect,
) -> Result<()> {
    // A refused commit's bytes then match no started delivery below.
    ensure!(
        refused
            .iter()
            .all(|payload| started.iter().all(|started| started.payload != *payload)),
        "a refused commit shares its payload with a started delivery"
    );
    for (pane, received) in bytes.iter().enumerate() {
        ensure!(
            received.len() % PAYLOAD == 0,
            "pane {pane}: bytes are not whole payloads"
        );
        let mut seen = Vec::new();
        for chunk in received.chunks(PAYLOAD) {
            let delivery = started
                .iter()
                .find(|started| started.pane == pane && started.payload == chunk)
                .with_context(|| format!("pane {pane}: bytes of no delivery started for it"))?;
            ensure!(
                !seen.contains(&delivery.payload),
                "pane {pane}: a delivery received twice"
            );
            seen.push(delivery.payload);
            if expect == Expect::Counted {
                let listed = completion.is_some_and(|completion| {
                    completion.contains(&(delivery.connection, delivery.delivery, Outcome::Unknown))
                });
                ensure!(
                    listed,
                    "pane {pane}: bytes of a delivery not listed unknown"
                );
            }
        }
        if expect != Expect::SetAside {
            let own: Vec<_> = started.iter().filter(|s| s.pane == pane).collect();
            ensure!(
                own.len() == 1 && seen == [own[0].payload],
                "pane {pane}: its delivery was not received exactly once"
            );
        }
    }
    Ok(())
}

/// The one decision of a run. All byte checks are in `matcher`. Besides
/// them: every delivery has an outcome; a killed client's delivery is
/// `unknown` (so an accepted one's client was not killed); a control run's
/// deliveries are accepted; a counted run's are `unknown` after the
/// harness's own stop killed their clients with `SIGKILL`, and its
/// completion lists exactly them, `unknown`; a completion of a run set
/// aside lists only its deliveries (those still in flight at the locked
/// step), once each, with the outcomes their records reported.
// Mutation: skip `matcher`; the swap control then passes and the test fails.
fn judge(
    bytes: &[Vec<u8>; 2],
    started: &[Started],
    refused: &[[u8; PAYLOAD]],
    completion: Option<&[(Uuid, u64, Outcome)]>,
    expect: Expect,
) -> Result<()> {
    matcher(bytes, started, refused, completion, expect)?;
    for started in started {
        let outcome = started.outcome.context("a delivery has no outcome")?;
        let ending = started.ending.context("a delivery's client did not end")?;
        ensure!(
            ending.kill.is_none() || outcome == Outcome::Unknown,
            "a killed client's delivery is not unknown"
        );
        match expect {
            Expect::Accepted => ensure!(
                outcome == Outcome::AcceptedByTmux,
                "a control delivery was not accepted"
            ),
            Expect::Counted => ensure!(
                outcome == Outcome::Unknown && ending.stopped_by_probe(),
                "a counted delivery was not lost to the harness's stop"
            ),
            Expect::SetAside => {}
        }
    }
    let entry = |started: &Started| {
        (
            started.connection,
            started.delivery,
            started.outcome.unwrap_or(Outcome::Unknown),
        )
    };
    match (expect, completion) {
        (Expect::Counted, None) => bail!("a counted run has no completion"),
        (Expect::Counted, Some(completion)) => ensure!(
            completion.len() == started.len()
                && started
                    .iter()
                    .all(|started| completion.contains(&entry(started))),
            "the completion does not list exactly the started deliveries as unknown"
        ),
        (Expect::SetAside, Some(completion)) => ensure!(
            completion.iter().enumerate().all(|(index, listed)| {
                started.iter().any(|started| entry(started) == *listed)
                    && !completion[..index].contains(listed)
            }),
            "the completion lists a delivery not started, twice or with another outcome"
        ),
        _ => {}
    }
    Ok(())
}

/// Every delivery a completion lists (the revocation waited for it) had
/// its client reaped no later than the revocation returned.
fn reaped_before(
    started: &[Started],
    listed: &[(Uuid, u64, Outcome)],
    returned: Instant,
) -> Result<()> {
    for (connection, delivery, _) in listed {
        let reaped = started
            .iter()
            .find(|started| (started.connection, started.delivery) == (*connection, *delivery))
            .and_then(|started| started.ending)
            .and_then(|ending| ending.reaped);
        ensure!(
            reaped.is_some_and(|reaped| reaped <= returned),
            "revoke returned before a listed client was reaped"
        );
    }
    Ok(())
}

/// A recorder pane whose process is `/bin/sh` waiting for a `/bin/cat`
/// child in its process group. tmux resumes a stopped pane process, so the
/// harness stops the child, whose stop only its parent shell sees (and,
/// without job control, does not act on).
struct Reader {
    identity: PaneIdentity,
    /// The `cat` child, and its pid as text for `ps`.
    pid: Pid,
    cat: String,
    path: PathBuf,
    sentinels: usize,
    offset: usize,
}

impl Reader {
    fn split(server: &Server<'_>, base: &PaneIdentity, tag: &str) -> Result<Self> {
        ensure!(
            tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid reader tag"
        );
        // Relative to the private fixture working directory, as the other
        // recorders are.
        let path = server.dir.join(format!("{tag}.bytes"));
        let ready = server.dir.join(format!("{tag}.ready"));
        // A background list without job control stays in the shell's
        // process group (the terminal's foreground group); its standard
        // input is the terminal through the duplicated descriptor.
        let command = format!(
            "exec /bin/sh -c 'trap \"\" HUP TERM; stty raw -echo || exit 1; \
             exec 3<&0; /bin/cat <&3 3<&- >> {tag}.bytes & \
             printf \"%s\\n\" \"$!\" > {tag}.pid; mv {tag}.pid {tag}.ready; \
             exec 3<&-; wait'",
        );
        let id = server.fixture(&[
            "split-window",
            "-d",
            "-t",
            &base.pane_id,
            "-P",
            "-F",
            "#{pane_id}",
            &command,
        ])?;
        let id = String::from_utf8(id)?.trim_end().to_owned();
        let fields = server.fixture(&[
            "display-message",
            "-p",
            "-t",
            &id,
            "#{session_id}\t#{window_id}\t#{pane_id}\t#{pane_pid}",
        ])?;
        let fields = String::from_utf8(fields)?;
        let [session_id, window_id, pane_id, pane_pid] = fields
            .trim_end_matches('\n')
            .split('\t')
            .collect::<Vec<_>>()[..]
        else {
            bail!("the reader pane has no identity");
        };
        ensure!(pane_id == id, "the reader pane changed");
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        let cat = loop {
            let written = fs::read_to_string(&ready).unwrap_or_default();
            if let Some(cat) = written.strip_suffix('\n')
                && path.is_file()
            {
                break cat.to_owned();
            }
            ensure!(Instant::now() < deadline, "the reader did not start");
            thread::sleep(Duration::from_millis(2));
        };
        ensure!(
            !cat.is_empty() && cat.bytes().all(|b| b.is_ascii_digit()),
            "invalid reader pid"
        );
        let pid = cat
            .parse()
            .ok()
            .and_then(Pid::from_raw)
            .context("reader pid")?;
        let reader = Self {
            identity: PaneIdentity {
                generation: base.generation.clone(),
                session_id: session_id.into(),
                window_id: window_id.into(),
                pane_id: pane_id.into(),
                pane_pid: pane_pid.into(),
            },
            pid,
            cat,
            path,
            sentinels: 0,
            offset: 0,
        };
        reader.verify(server)?;
        Ok(reader)
    }

    fn data(&self) -> Result<Vec<u8>> {
        Ok(fs::read(&self.path)?)
    }

    /// Bytes written since the last drain (none while the reader is stopped).
    fn unread(&self) -> Result<usize> {
        Ok(self.data()?.len() - self.offset)
    }

    /// Whether the pid is still this reader's `cat`.
    fn is_cat(&self, server: &Server<'_>) -> Result<bool> {
        let comm = server.process(&self.cat, "comm")?;
        Ok(comm.is_some_and(|comm| matches!(comm.trim_end(), "/bin/cat" | "cat")))
    }

    /// The pane is live with the same shell, and the child pid is still a
    /// `cat` whose parent is that shell: only then is it signalled.
    fn verify(&self, server: &Server<'_>) -> Result<()> {
        let current = server.fixture(&[
            "display-message",
            "-p",
            "-t",
            &self.identity.pane_id,
            "#{pane_pid} #{pane_dead}",
        ])?;
        ensure!(
            String::from_utf8(current)?.trim_end() == format!("{} 0", self.identity.pane_pid),
            "the reader pane is dead or has another process"
        );
        ensure!(self.is_cat(server)?, "the reader pid is not cat");
        ensure!(
            server
                .process(&self.cat, "ppid")?
                .is_some_and(|ppid| ppid.trim() == self.identity.pane_pid),
            "the reader cat is not the pane shell's child"
        );
        Ok(())
    }

    fn stop(&self, server: &Server<'_>) -> Result<()> {
        self.verify(server)?;
        kill_process(self.pid, Signal::STOP)?;
        let deadline = Instant::now() + WAIT;
        loop {
            let stat = server.process(&self.cat, "stat")?.unwrap_or_default();
            ensure!(Instant::now() < deadline, "the reader did not stop");
            if stat.trim_start().starts_with('T') {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn resume(&self, server: &Server<'_>) -> Result<()> {
        self.verify(server)?;
        Ok(kill_process(self.pid, Signal::CONT)?)
    }

    /// After its pane or the server is gone: wait until the `cat` has
    /// exited (it reads end of file). One that does not is a failure and is
    /// not signalled: once its pane is gone it cannot be told apart from
    /// another process that reuses the pid.
    fn wait_gone(&self, server: &Server<'_>) -> Result<()> {
        let deadline = Instant::now() + SETTLE;
        while self.is_cat(server)? {
            ensure!(
                Instant::now() < deadline,
                "a reader did not exit after its pane closed"
            );
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Everything the reader wrote since the last drain, up to the sentinel
    /// this drain sent (counted cumulatively, never an earlier one).
    // Mutation: return once the file ends with any sentinel.
    fn drain(&mut self, server: &Server<'_>) -> Result<Vec<u8>> {
        let hex: Vec<String> = SENTINEL.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut args = vec!["send-keys", "-H", "-t", self.identity.pane_id.as_str()];
        args.extend(hex.iter().map(String::as_str));
        server.fixture(&args)?;
        self.sentinels += 1;
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        loop {
            let data = self.data()?;
            let count = data
                .windows(PAYLOAD)
                .filter(|window| *window == SENTINEL.as_slice())
                .count();
            if count == self.sentinels {
                let segment = &data[self.offset..];
                let body = segment
                    .strip_suffix(SENTINEL.as_slice())
                    .context("bytes after the drain sentinel")?;
                ensure!(
                    !body
                        .windows(PAYLOAD)
                        .any(|window| window == SENTINEL.as_slice()),
                    "an earlier sentinel inside the drained bytes"
                );
                let body = body.to_vec();
                self.offset = data.len();
                return Ok(body);
            }
            ensure!(count < self.sentinels, "the reader repeated a sentinel");
            ensure!(Instant::now() < deadline, "the reader could not be drained");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

enum Run {
    Counted,
    NotProduced(&'static str),
}

/// What a run has started, for the judge and for setting it aside.
struct Flight {
    viewers: Vec<Viewer>,
    committed: Vec<Committed>,
    handles: Vec<JoinHandle<()>>,
    started: Vec<Started>,
    refused: Vec<[u8; PAYLOAD]>,
    probes: Vec<(String, Probe)>,
    revoke: Option<JoinHandle<Completion>>,
    channels: [String; 2],
}

/// The deliveries a run committed and handed to the product `deliver`.
struct Handed {
    committed: Vec<Committed>,
    handles: Vec<JoinHandle<()>>,
    started: Vec<Started>,
}

#[derive(Default)]
struct Counts {
    controls: usize,
    swap_rejected: bool,
    counted: usize,
    not_produced: usize,
    reasons: HashMap<&'static str, usize>,
}

struct Harness<'a> {
    server: &'a Server<'a>,
    base: PaneIdentity,
    adapter: Arc<Adapter>,
    spawner: Arc<FaultSpawner>,
    state: Arc<product::State>,
    readers: Vec<Reader>,
    panes: Vec<(Pane, TargetToken)>,
    generation: usize,
    /// Input clients the harness expects launched so far, in all runs.
    expected_inputs: usize,
    counts: Counts,
}

impl Harness<'_> {
    /// Replace the recorder panes, drain each new one once (its input queue
    /// is empty before any run), and resolve them.
    async fn new_readers(&mut self) -> Result<()> {
        // A reader leaves the list only once its exit is seen, and joins it
        // as soon as it exists, so `cleanup` sees every reader on failure.
        while let Some(reader) = self.readers.last() {
            reader.resume(self.server)?;
            self.server
                .fixture(&["kill-pane", "-t", &reader.identity.pane_id])?;
            reader.wait_gone(self.server)?;
            self.readers.pop();
        }
        self.generation += 1;
        for side in ["a", "b"] {
            let tag = format!("p13-{}{side}", self.generation);
            self.readers
                .push(Reader::split(self.server, &self.base, &tag)?);
            let reader = self.readers.last_mut().expect("just added");
            ensure!(
                reader.drain(self.server)?.is_empty(),
                "a new reader received bytes before any run"
            );
        }
        self.refresh_panes().await
    }

    /// A fresh observation of both recorder panes, outside any measured step.
    async fn refresh_panes(&mut self) -> Result<()> {
        self.adapter.refresh().await;
        self.panes = self
            .readers
            .iter()
            .map(|reader| {
                Ok((
                    handle(&self.adapter, &reader.identity)?,
                    identity::token(&self.adapter.key, &reader.identity),
                ))
            })
            .collect::<Result<_>>()?;
        Ok(())
    }

    /// One new session with a view, a frame and a grant on each pane.
    async fn viewers(&mut self) -> Result<Vec<Viewer>> {
        self.refresh_panes().await?;
        let session = product::session(&self.state).map_err(refused)?;
        let mut viewers = Vec::new();
        for (pane, token) in &self.panes {
            viewers.push(
                Viewer::open(&self.state, session, *pane, *token)
                    .await
                    .map_err(refused)?,
            );
        }
        Ok(viewers)
    }

    fn lock(&self, channels: &[String; 2]) -> Result<()> {
        for channel in channels {
            self.server.fixture(&["wait-for", "-L", channel])?;
        }
        Ok(())
    }

    /// Release each channel and take it again: no queue holds it any more.
    fn release(&self, channels: &[String; 2]) -> Result<()> {
        for channel in channels {
            self.server.fixture(&["wait-for", "-U", channel])?;
            ensure!(
                self.server
                    .fixture_within(&["wait-for", "-L", channel], SETTLE)?,
                "a lock could not be taken again"
            );
            self.server.fixture(&["wait-for", "-U", channel])?;
        }
        Ok(())
    }

    fn arm(&self, run: usize, kind: char) -> [String; 2] {
        let mut channels = [String::new(), String::new()];
        for (index, reader) in self.readers.iter().enumerate() {
            let channel = format!("rrxp13{kind}{run}l{index}");
            self.spawner.arm(
                &reader.identity.pane_id,
                Fault {
                    ready: format!("rrxp13{kind}{run}r{index}"),
                    channel: channel.clone(),
                },
            );
            channels[index] = channel;
        }
        channels
    }

    fn commit_all(&mut self, run: usize, kind: u8, viewers: &[Viewer]) -> Result<Handed> {
        let mut committed = Vec::new();
        let mut handles = Vec::new();
        let mut started = Vec::new();
        for (pane, viewer) in viewers.iter().enumerate() {
            let bytes = payload(run, pane, kind);
            let mut delivery = viewer.commit(1, &bytes).map_err(refused)?;
            started.push(Started {
                pane,
                connection: viewer.connection(),
                delivery: 1,
                payload: bytes,
                outcome: None,
                ending: None,
            });
            handles.push(viewer.deliver(&mut delivery));
            committed.push(delivery);
            self.expected_inputs += 1;
        }
        Ok(Handed {
            committed,
            handles,
            started,
        })
    }

    /// The outcome of each record and how each delivery's client collector
    /// ended, by pane.
    async fn settle_table(
        &self,
        started: &mut [Started],
        committed: &[Committed],
        probes: &[(String, Probe)],
    ) -> Result<()> {
        ensure!(
            probes.len() == started.len(),
            "{} clients for {} deliveries",
            probes.len(),
            started.len()
        );
        for (started, delivery) in started.iter_mut().zip(committed) {
            let pane_id = &self.readers[started.pane].identity.pane_id;
            let (_, probe) = probes
                .iter()
                .find(|(pane, _)| pane == pane_id)
                .context("a delivery has no client")?;
            started.outcome = delivery.outcome().await;
            started.ending = probe.ending();
        }
        Ok(())
    }

    fn inputs_as_expected(&self) -> Result<()> {
        ensure!(
            self.spawner.inputs() == self.expected_inputs,
            "input clients launched: {}, expected {}",
            self.spawner.inputs(),
            self.expected_inputs
        );
        Ok(())
    }

    async fn drain_all(&mut self) -> Result<[Vec<u8>; 2]> {
        let first = self.readers[0].drain(self.server)?;
        let second = self.readers[1].drain(self.server)?;
        Ok([first, second])
    }

    /// The insertion alone: the client waits on the lock, then the delivery
    /// is accepted and received once.
    async fn control(&mut self, run: usize) -> Result<()> {
        let viewers = self.viewers().await?;
        let channels = self.arm(run, 'c');
        self.lock(&channels)?;
        let Handed {
            committed,
            handles,
            mut started,
        } = self.commit_all(run, b'C', &viewers)?;
        for index in 0..2 {
            let ready = format!("rrxp13c{run}r{index}");
            ensure!(
                self.server.fixture_within(&["wait-for", &ready], SETTLE)?,
                "control client did not reach the fault point"
            );
        }
        time::sleep(Duration::from_millis(200)).await;
        let probes = self.spawner.take_probes();
        ensure!(
            probes.len() == 2,
            "control spawned {} clients",
            probes.len()
        );
        for delivery in &committed {
            ensure!(
                delivery.outcome().await.is_none(),
                "control delivery finished on a held lock"
            );
        }
        ensure!(
            probes.iter().all(|(_, probe)| probe.ending().is_none()),
            "control client did not wait on the held lock"
        );
        for channel in &channels {
            self.server.fixture(&["wait-for", "-U", channel])?;
        }
        for handle in handles {
            time::timeout(SETTLE, handle)
                .await
                .context("control delivery did not return")??;
        }
        self.settle_table(&mut started, &committed, &probes).await?;
        for channel in &channels {
            ensure!(
                self.server
                    .fixture_within(&["wait-for", "-L", channel], SETTLE)?,
                "control lock could not be taken again"
            );
            self.server.fixture(&["wait-for", "-U", channel])?;
        }
        let bytes = self.drain_all().await?;
        judge(&bytes, &started, &[], None, Expect::Accepted)?;
        self.inputs_as_expected()?;
        for viewer in viewers {
            viewer.close().await;
        }
        product::revoke_all(self.state.clone()).await;
        self.spawner.disarm();
        self.counts.controls += 1;
        Ok(())
    }

    /// A delivery finished before the harness stopped its client: the run
    /// is set aside only if every finished delivery's own client collector
    /// ended by its deadline or with a late reap.
    async fn finished_early(&mut self, mut flight: Flight, limit: Instant) -> Result<Run> {
        // Outcomes first: a client registers its probe before its record
        // can have an outcome, so the probes taken next include theirs.
        let mut finished = Vec::new();
        for (started, delivery) in flight.started.iter().zip(&flight.committed) {
            if delivery.outcome().await.is_some() {
                finished.push(started.pane);
            }
        }
        flight.probes.extend(self.spawner.take_probes());
        for pane in finished {
            let pane_id = &self.readers[pane].identity.pane_id;
            let excused = flight
                .probes
                .iter()
                .filter(|(pane, _)| pane == pane_id)
                .any(|(_, probe)| probe.ending().is_some_and(|ending| late(&ending, limit)));
            ensure!(
                excused,
                "a delivery finished before the harness stopped its client"
            );
        }
        self.set_aside(flight, "deadline").await
    }

    async fn counted(&mut self, run: usize, swap_control: bool) -> Result<Run> {
        let viewers = self.viewers().await?;
        let channels = self.arm(run, 'n');
        self.lock(&channels)?;
        for reader in &self.readers {
            reader.stop(self.server)?;
        }
        let t0 = Instant::now();
        let limit = t0 + TMUX_COMMAND_TIMEOUT;
        let Handed {
            committed,
            handles,
            started,
        } = self.commit_all(run, b'D', &viewers)?;
        let refused: Vec<_> = (0..2).map(|pane| payload(run, pane, b'R')).collect();
        let mut flight = Flight {
            viewers,
            committed,
            handles,
            started,
            refused,
            probes: Vec::new(),
            revoke: None,
            channels,
        };

        // 1. Both clients ran send-keys and wait on the held lock.
        for index in 0..2 {
            let ready = format!("rrxp13n{run}r{index}");
            if !self.server.fixture_within(&["wait-for", &ready], WAIT)? {
                return self.set_aside(flight, "ready").await;
            }
        }
        for delivery in &flight.committed {
            if delivery.outcome().await.is_some() {
                return self.finished_early(flight, limit).await;
            }
        }

        // 2. The revocation's locked step, then commits from the old grants.
        flight.revoke = Some(tokio::spawn(product::revoke_all(self.state.clone())));
        let deadline = Instant::now() + WAIT;
        loop {
            let invalidated = flight.viewers.iter().all(Viewer::invalidated);
            // Seen within the bound, not merely at a later look.
            if Instant::now() >= deadline {
                return self.set_aside(flight, "invalidation").await;
            }
            if invalidated {
                break;
            }
            time::sleep(Duration::from_millis(1)).await;
        }
        for delivery in &flight.committed {
            if delivery.outcome().await.is_some() {
                return self.finished_early(flight, limit).await;
            }
        }
        for (pane, viewer) in flight.viewers.iter().enumerate() {
            match viewer.commit(2, &flight.refused[pane]) {
                Err(Refusal::Revoked) => {}
                other => bail!(
                    "a commit after the locked step was not refused revoked: {:?}",
                    other.err()
                ),
            }
        }
        self.inputs_as_expected()?;
        ensure!(
            !flight.revoke.as_ref().is_some_and(JoinHandle::is_finished),
            "revoke returned before the clients were stopped"
        );

        // 3. The harness stops both clients.
        flight.probes = self.spawner.take_probes();
        ensure!(
            flight.probes.len() == 2,
            "{} clients for two deliveries",
            flight.probes.len()
        );
        for (_, probe) in &flight.probes {
            probe.stop();
        }
        let deadline = Instant::now() + SETTLE;
        while flight
            .probes
            .iter()
            .any(|(_, probe)| probe.ending().is_none())
        {
            ensure!(Instant::now() < deadline, "a stopped client was not reaped");
            time::sleep(Duration::from_millis(1)).await;
        }
        let endings: Vec<_> = flight
            .probes
            .iter()
            .filter_map(|(_, probe)| probe.ending())
            .collect();
        // Another kill cause, no kill or no reap fails before any reason to
        // set the run aside is considered.
        // A stop that is not the harness's own `SIGKILL` fails too.
        ensure!(
            endings.iter().all(|ending| match ending.kill {
                Some(Kill::Stop) => ending.stopped_by_probe(),
                Some(Kill::Deadline) => ending.reaped.is_some(),
                _ => false,
            }),
            "a client ended other than by the harness's stop or its deadline"
        );
        if endings.iter().any(|ending| late(ending, limit)) {
            return self.set_aside(flight, "deadline").await;
        }

        // 4. The completion, returned after both reaps.
        let revoke = flight.revoke.take().expect("revoke started");
        let completion = time::timeout(SETTLE, revoke)
            .await
            .context("revoke did not return")??;
        ensure!(
            endings.iter().all(|ending| ending
                .reaped
                .is_some_and(|reaped| reaped <= completion.returned)),
            "revoke returned before a client was reaped"
        );
        for handle in flight.handles.drain(..) {
            time::timeout(SETTLE, handle)
                .await
                .context("a delivery did not return")??;
        }
        for reader in &self.readers {
            ensure!(reader.unread()? == 0, "a stopped reader wrote bytes");
        }

        // 5. Only now release the queues and resume the readers.
        self.release(&flight.channels)?;
        for reader in &self.readers {
            reader.resume(self.server)?;
        }
        let bytes = self.drain_all().await?;
        self.spawner.disarm();
        let mut started = std::mem::take(&mut flight.started);
        self.settle_table(&mut started, &flight.committed, &flight.probes)
            .await?;

        // 6. The judge.
        let judged = |bytes: &[Vec<u8>; 2]| {
            judge(
                bytes,
                &started,
                &flight.refused,
                Some(&completion.entries),
                Expect::Counted,
            )
        };
        judged(&bytes)?;
        if swap_control {
            ensure!(
                judged(&[bytes[1].clone(), bytes[0].clone()]).is_err(),
                "the judge accepted the panes' bytes exchanged"
            );
            self.counts.swap_rejected = true;
        }
        self.inputs_as_expected()?;
        for viewer in flight.viewers {
            viewer.close().await;
        }
        Ok(Run::Counted)
    }

    /// Settle everything the run started within one bound, then release,
    /// resume, drain and judge, and only then replace the readers. Any
    /// failure here fails the test.
    async fn set_aside(&mut self, mut flight: Flight, reason: &'static str) -> Result<Run> {
        let deadline = Instant::now() + SETTLE;
        loop {
            // Every client is launched inside `deliver`: once all deliver
            // tasks have returned, the probes taken next are all of them.
            let delivered = flight.handles.iter().all(JoinHandle::is_finished);
            let revoked = flight.revoke.as_ref().is_none_or(JoinHandle::is_finished);
            flight.probes.extend(self.spawner.take_probes());
            for (_, probe) in &flight.probes {
                probe.stop();
            }
            let reaped = flight
                .probes
                .iter()
                .all(|(_, probe)| probe.ending().is_some_and(|ending| ending.reaped.is_some()));
            let mut recorded = true;
            for delivery in &flight.committed {
                recorded &= delivery.outcome().await.is_some();
            }
            // Everything must have settled within the bound, not merely be
            // seen settled at a later look.
            ensure!(
                Instant::now() < deadline,
                "a run set aside did not settle ({reason})"
            );
            if delivered && revoked && reaped && recorded {
                break;
            }
            time::sleep(Duration::from_millis(5)).await;
        }
        for handle in flight.handles.drain(..) {
            handle.await.context("a delivery task failed")?;
        }
        let completion = match flight.revoke.take() {
            Some(revoke) => Some(revoke.await.context("the revoke task failed")?),
            None => None,
        };
        self.inputs_as_expected()?;
        let mut started = std::mem::take(&mut flight.started);
        self.settle_table(&mut started, &flight.committed, &flight.probes)
            .await?;
        self.release(&flight.channels)?;
        for reader in &self.readers {
            reader.resume(self.server)?;
        }
        let bytes = self.drain_all().await?;
        judge(
            &bytes,
            &started,
            &flight.refused,
            completion
                .as_ref()
                .map(|completion| completion.entries.as_slice()),
            Expect::SetAside,
        )?;
        if let Some(completion) = &completion {
            reaped_before(&started, &completion.entries, completion.returned)?;
        }
        self.spawner.disarm();
        for viewer in flight.viewers {
            viewer.close().await;
        }
        product::revoke_all(self.state.clone()).await;
        self.new_readers().await?;
        Ok(Run::NotProduced(reason))
    }

    fn not_produced(&mut self, reason: &'static str) -> Result<()> {
        self.counts.not_produced += 1;
        *self.counts.reasons.entry(reason).or_default() += 1;
        ensure!(
            self.counts.not_produced < NOT_PRODUCED_LIMIT,
            "{NOT_PRODUCED_LIMIT} runs not produced"
        );
        Ok(())
    }

    /// Resume every reader (whatever state a failure left it in), stop the
    /// server, and wait until each reader has exited.
    fn cleanup(&mut self) -> Result<()> {
        let mut result = Ok(());
        for reader in &self.readers {
            if let Err(error) = reader.resume(self.server) {
                result = result.and(Err(error));
            }
        }
        result = result.and(self.server.kill());
        for reader in &self.readers {
            if let Err(error) = reader.wait_gone(self.server) {
                result = result.and(Err(error));
            }
        }
        result
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t13_handed_then_lost_revocation() -> Result<()> {
    let dir = qualify::directory()?;
    let server = create_server(&dir)?;
    let base = server.start("p13-base")?;
    let spawner = Arc::new(FaultSpawner::default());
    let adapter = adapter(
        &dir,
        spawner.clone(),
        &base.pane.generation,
        false,
        "P-T13-handed-then-lost",
    )
    .await?;
    let mut harness = Harness {
        server: &server,
        base: base.pane.clone(),
        state: product::state(adapter.clone()),
        adapter,
        spawner,
        readers: Vec::new(),
        panes: Vec::new(),
        generation: 0,
        expected_inputs: 0,
        counts: Counts::default(),
    };
    let result = run(&mut harness).await;
    let cleanup = harness.cleanup();
    let result = result.and(cleanup);
    let counts = &harness.counts;
    qualify::emit(json!({
        "condition": "P-T13-handed-then-lost", "controls": counts.controls,
        "swap_control_rejected": counts.swap_rejected, "counted": counts.counted,
        "not_produced": counts.not_produced, "not_produced_reasons": counts.reasons,
        "status": if result.is_ok() { "pass" } else { "fail" },
    }));
    result
}

async fn run(harness: &mut Harness<'_>) -> Result<()> {
    harness.new_readers().await?;
    for run in 0..CONTROL_RUNS {
        harness.control(run).await?;
    }
    let mut attempt = 0;
    // The swap control: one run as counted, not counted itself.
    while !harness.counts.swap_rejected {
        if let Run::NotProduced(reason) = harness.counted(attempt, true).await? {
            harness.not_produced(reason)?;
        }
        attempt += 1;
    }
    while harness.counts.counted < COUNTED_RUNS {
        match harness.counted(attempt, false).await? {
            Run::Counted => harness.counts.counted += 1,
            Run::NotProduced(reason) => harness.not_produced(reason)?,
        }
        attempt += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cockpit::tmux::template::{Nonce, ServerGeneration, Template};

    /// Two deliveries with this outcome; a killed client ended by
    /// `SIGKILL`, and a stop is the harness's own.
    fn started(outcome: Outcome, kill: Option<Kill>) -> Vec<Started> {
        let ending = Ending {
            kill,
            reaped: Some(Instant::now()),
            signal: kill.map(|_| Signal::KILL.as_raw()),
            requested: kill == Some(Kill::Stop),
        };
        (0..2)
            .map(|pane| Started {
                pane,
                connection: Uuid::from_u128(pane as u128 + 1),
                delivery: 1,
                payload: payload(7, pane, b'D'),
                outcome: Some(outcome),
                ending: Some(ending),
            })
            .collect()
    }

    fn completion(started: &[Started]) -> Vec<(Uuid, u64, Outcome)> {
        started
            .iter()
            .map(|s| (s.connection, s.delivery, s.outcome.unwrap()))
            .collect()
    }

    /// The judge accepts each pane's own listed unknown delivery once, and
    /// rejects any other byte, a repeat, or an unlisted delivery.
    // Mutations: drop the refused, repeat, listing or per-pane check.
    #[test]
    fn p_t13_judge_matches_bytes_to_the_completion() {
        let started = started(Outcome::Unknown, Some(Kill::Stop));
        let refused = [payload(7, 0, b'R'), payload(7, 1, b'R')];
        let completion = completion(&started);
        let own = [started[0].payload.to_vec(), started[1].payload.to_vec()];
        let judged = |bytes: [Vec<u8>; 2], completion: &[(Uuid, u64, Outcome)], expect| {
            judge(&bytes, &started, &refused, Some(completion), expect)
        };
        assert!(judged(own.clone(), &completion, Expect::Counted).is_ok());
        let swapped = [own[1].clone(), own[0].clone()];
        assert!(judged(swapped, &completion, Expect::Counted).is_err());
        let repeated = [[own[0].clone(), own[0].clone()].concat(), own[1].clone()];
        assert!(judged(repeated, &completion, Expect::SetAside).is_err());
        let with_refused = [
            [own[0].clone(), refused[0].to_vec()].concat(),
            own[1].clone(),
        ];
        assert!(judged(with_refused, &completion, Expect::SetAside).is_err());
        let shared = [started[0].payload, refused[1]];
        assert!(judge(&own, &started, &shared, Some(&completion), Expect::Counted).is_err());
        let other_run = [payload(8, 0, b'D').to_vec(), own[1].clone()];
        assert!(judged(other_run, &completion, Expect::SetAside).is_err());
        assert!(judged(own.clone(), &completion[..1], Expect::Counted).is_err());
        let mut extra = completion.clone();
        extra.push((Uuid::from_u128(9), 1, Outcome::Unknown));
        assert!(judged(own.clone(), &extra, Expect::Counted).is_err());
        let accepted: Vec<_> = completion
            .iter()
            .map(|(c, d, _)| (*c, *d, Outcome::AcceptedByTmux))
            .collect();
        assert!(judged(own.clone(), &accepted, Expect::Counted).is_err());
        assert!(judged([Vec::new(), Vec::new()], &completion, Expect::SetAside).is_ok());
        assert!(judged([Vec::new(), own[1].clone()], &completion, Expect::Counted).is_err());
    }

    /// The judge checks each delivery's outcome against its client's kill
    /// cause, and a set-aside completion against the records' outcomes.
    // Mutations: drop the killed-means-unknown, accepted-means-not-killed,
    // counted-stop or set-aside completion check.
    #[test]
    fn p_t13_judge_matches_outcomes_to_kill_causes() {
        let none: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        let accepted_killed = started(Outcome::AcceptedByTmux, Some(Kill::Stop));
        assert!(judge(&none, &accepted_killed, &[], None, Expect::SetAside).is_err());
        let accepted = started(Outcome::AcceptedByTmux, None);
        assert!(judge(&none, &accepted, &[], None, Expect::SetAside).is_ok());
        let unknown_deadline = started(Outcome::Unknown, Some(Kill::Deadline));
        let own = [
            unknown_deadline[0].payload.to_vec(),
            unknown_deadline[1].payload.to_vec(),
        ];
        let listed = completion(&unknown_deadline);
        assert!(judge(&own, &unknown_deadline, &[], Some(&listed), Expect::Counted).is_err());
        let unknown_stop = started(Outcome::Unknown, Some(Kill::Stop));
        let mut wrong = completion(&unknown_stop);
        wrong[0].2 = Outcome::AcceptedByTmux;
        assert!(judge(&none, &unknown_stop, &[], Some(&wrong), Expect::SetAside).is_err());
        let right = completion(&unknown_stop);
        assert!(judge(&none, &unknown_stop, &[], Some(&right), Expect::SetAside).is_ok());
        // Set aside: only the deliveries still in flight at the locked step.
        assert!(
            judge(
                &none,
                &unknown_stop,
                &[],
                Some(&right[1..]),
                Expect::SetAside
            )
            .is_ok()
        );
        let twice = [right[0], right[0]];
        assert!(judge(&none, &unknown_stop, &[], Some(&twice), Expect::SetAside).is_err());
        let unstarted = [(Uuid::from_u128(9), 1, Outcome::Unknown)];
        assert!(
            judge(
                &none,
                &unknown_stop,
                &[],
                Some(&unstarted),
                Expect::SetAside
            )
            .is_err()
        );
        // Counted: the stop must be the harness's own, ending by `SIGKILL`.
        let own_stop = [
            unknown_stop[0].payload.to_vec(),
            unknown_stop[1].payload.to_vec(),
        ];
        assert!(judge(&own_stop, &unknown_stop, &[], Some(&right), Expect::Counted).is_ok());
        for change in [
            |ending: &mut Ending| ending.requested = false,
            |ending: &mut Ending| ending.signal = None,
        ] {
            let mut other = unknown_stop.clone();
            other
                .iter_mut()
                .for_each(|s| change(s.ending.as_mut().unwrap()));
            assert!(judge(&own_stop, &other, &[], Some(&right), Expect::Counted).is_err());
        }
        let control = [accepted[0].payload.to_vec(), accepted[1].payload.to_vec()];
        assert!(judge(&control, &accepted, &[], None, Expect::Accepted).is_ok());
        let control_unknown = started(Outcome::Unknown, None);
        let control_bytes = [
            control_unknown[0].payload.to_vec(),
            control_unknown[1].payload.to_vec(),
        ];
        assert!(
            judge(
                &control_bytes,
                &control_unknown,
                &[],
                None,
                Expect::Accepted
            )
            .is_err()
        );
    }

    /// A listed delivery's client must be reaped no later than the return.
    // Mutation: drop the comparison with the return.
    #[test]
    fn p_t13_listed_clients_reaped_before_the_return() {
        let started = started(Outcome::Unknown, Some(Kill::Stop));
        let listed = completion(&started);
        let reaped = started[0].ending.unwrap().reaped.unwrap();
        assert!(reaped_before(&started, &listed, reaped).is_ok());
        assert!(reaped_before(&started, &listed[1..], reaped).is_ok());
        let early = reaped - Duration::from_millis(1);
        assert!(reaped_before(&started, &listed, early).is_err());
        let unstarted = [(Uuid::from_u128(9), 1, Outcome::Unknown)];
        assert!(reaped_before(&started, &unstarted, reaped).is_err());
    }

    /// The fault directly follows send-keys, the end line directly follows
    /// the fault, and the copy differs from the product argv only by it.
    // Mutation: insert after the begin line.
    #[test]
    fn p_t13_fault_follows_send_keys() {
        let socket = "/private/tmp/rrx-test/s";
        let pane = PaneIdentity {
            generation: ServerGeneration::parse(&format!("{socket}\t123\t456\t3.8\n"), socket)
                .unwrap(),
            session_id: "$7".into(),
            window_id: "@8".into(),
            pane_id: "%9".into(),
            pane_pid: "789".into(),
        };
        let invocation = Template::Input(&pane, b"ab")
            .build(&Nonce::random())
            .unwrap();
        let fault = Fault {
            ready: "r1".into(),
            channel: "l1".into(),
        };
        let argv = with_fault(&invocation, &fault).unwrap();
        let branch = &argv[argv.len() - 2];
        let expected = format!(
            "send-keys -H -t %9 61 62 ; wait-for -S r1 ; wait-for -L l1 ; wait-for -U l1 ; \
             display-message -p \"{}\"",
            invocation.test_markers().unwrap().end
        );
        assert!(branch.contains(&expected), "{branch}");
        assert_eq!(input_target(invocation.argv()).as_deref(), Some("%9"));
        assert_eq!(input_target(&argv).as_deref(), Some("%9"));
    }
}
