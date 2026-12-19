use super::{
    Adapter, Directory, ProvenVersion, identity, limits_digest,
    listing::EntryTime,
    spawn::{Client, Executable, Failure, FutureOf, Output, Request, Spawner},
    template::Template,
};
use crate::cockpit::{
    limits::{COCKPIT_OBSERVATION_TTL, COCKPIT_OVERVIEW_PAGE_BYTES, TMUX_PROVEN_VERSIONS},
    server::{Outcome, Pane, Refusal, State},
};
use std::{
    collections::VecDeque,
    fs, io,
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::UnixListener,
    },
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::oneshot;

const CLIENT: &str = "tmux 3.8";
const SERVER: &str = "3.8";
const ROW: &str = "$1\t@2\t%3\t40\t0\t\t\t10\t0\tsession\twindow\ttitle\tcodex\t/tmp";
// A second pane of the same server that is not tailed.
const ROW_B: &str = "$1\t@2\t%4\t41\t0\t\t\t10\t0\tsession\twindow\tother\tzsh\t/tmp";

fn pin(client: &'static str, server: &'static str, restricted_input: bool) -> ProvenVersion {
    ProvenVersion {
        client,
        server,
        restricted_input,
        limits_digest: Box::leak(limits_digest(restricted_input).into_boxed_str()),
    }
}

enum Response {
    Generation {
        socket: Option<&'static str>,
        version: &'static str,
    },
    Proven(String),
    /// `list-panes` rows; each is given this call's row marker once, so a
    /// row may carry a newline inside a free-text value.
    Rows(Vec<String>),
    RefusedGeneration,
    RefusedPane,
    Lost,
    /// The launch fails: no client process exists.
    SpawnError,
}

struct Trial {
    response: Response,
    gate: Option<oneshot::Receiver<()>>,
}

/// Blocks one call of a fake method until the test resumes it.
struct Hold {
    reached: oneshot::Sender<()>,
    resume: mpsc::Receiver<()>,
}

#[derive(Default)]
struct Fake {
    /// Command clients launched (a failed launch is not counted).
    spawns: AtomicUsize,
    /// Command launch attempts, including failed ones.
    attempts: AtomicUsize,
    stopped: Arc<AtomicUsize>,
    trial: Mutex<VecDeque<Trial>>,
    entered: tokio::sync::Notify,
    // Inside `prepare`, after the per-command lstat and before the commit.
    hold_executable: Mutex<Option<Hold>>,
    // After the commit and before the client exists.
    hold_spawn: Mutex<Option<Hold>>,
}

impl Fake {
    fn enqueue(&self, response: Response) {
        self.trial.lock().unwrap().push_back(Trial {
            response,
            gate: None,
        });
    }

    fn pause(&self, response: Response) -> oneshot::Sender<()> {
        let (release, gate) = oneshot::channel();
        self.trial.lock().unwrap().push_back(Trial {
            response,
            gate: Some(gate),
        });
        release
    }

    fn count(&self) -> usize {
        self.spawns.load(Ordering::SeqCst)
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    fn hold(slot: &Mutex<Option<Hold>>) -> (oneshot::Receiver<()>, mpsc::Sender<()>) {
        let (reached, reached_rx) = oneshot::channel();
        let (resume_tx, resume) = mpsc::channel();
        *slot.lock().unwrap() = Some(Hold { reached, resume });
        (reached_rx, resume_tx)
    }

    fn wait_hold(slot: &Mutex<Option<Hold>>) {
        let hold = slot.lock().unwrap().take();
        if let Some(Hold { reached, resume }) = hold {
            let _ = reached.send(());
            let _ = resume.recv();
        }
    }
}

impl Spawner for Fake {
    fn executable(&self) -> io::Result<Option<Executable>> {
        Self::wait_hold(&self.hold_executable);
        Ok(None)
    }

    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>> {
        let (reply, gate) = match request {
            Request::Version => (ok(format!("{CLIENT}\n")), None),
            Request::Command(invocation) => {
                Self::wait_hold(&self.hold_spawn);
                self.attempts.fetch_add(1, Ordering::SeqCst);
                let Trial { response, gate } = self
                    .trial
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected tmux command");
                let found = invocation.test_markers();
                let markers = || found.as_ref().expect("guarded invocation");
                let reply = match response {
                    Response::Generation { socket, version } => {
                        assert_eq!(invocation.argv()[3], "display-message");
                        let path = socket.map_or(invocation.argv()[2].as_str(), |path| path);
                        ok(format!("{path}\t100\t200\t{version}\n"))
                    }
                    Response::Proven(body) => {
                        ok(format!("{}\n{body}{}\n", markers().begin, markers().end))
                    }
                    Response::Rows(rows) => {
                        let body: String = rows
                            .iter()
                            .map(|row| format!("{}\t{row}\n", markers().row))
                            .collect();
                        ok(format!("{}\n{body}{}\n", markers().begin, markers().end))
                    }
                    Response::RefusedGeneration => {
                        ok(format!("{}\n", markers().refused_generation))
                    }
                    Response::RefusedPane => ok(format!("{}\n", markers().refused_pane)),
                    Response::Lost => Err(Failure::Unavailable),
                    Response::SpawnError => {
                        self.entered.notify_one();
                        return Err(io::Error::other("exec failed"));
                    }
                };
                self.spawns.fetch_add(1, Ordering::SeqCst);
                self.entered.notify_one();
                (reply, gate)
            }
        };
        Ok(Box::new(FakeChild {
            gate,
            reply: Some(reply),
            stopped: self.stopped.clone(),
        }))
    }
}

#[allow(clippy::unnecessary_wraps)]
fn ok(text: String) -> Result<Output, Failure> {
    Ok(Output {
        success: true,
        stdout: text.into_bytes(),
    })
}

struct FakeChild {
    gate: Option<oneshot::Receiver<()>>,
    reply: Option<Result<Output, Failure>>,
    stopped: Arc<AtomicUsize>,
}

impl Client for FakeChild {
    fn wait(&mut self) -> FutureOf<'_, Result<Output, Failure>> {
        Box::pin(async {
            if let Some(gate) = &mut self.gate {
                gate.await.map_err(|_| Failure::Unavailable)?;
            }
            self.reply.take().unwrap()
        })
    }

    fn stop(&mut self) -> FutureOf<'_, ()> {
        Box::pin(async {
            self.stopped.fetch_add(1, Ordering::SeqCst);
        })
    }
}

pub(in crate::cockpit) struct Fixture {
    pub(in crate::cockpit) adapter: Arc<Adapter>,
    fake: Arc<Fake>,
    directory: Directory,
    listener: UnixListener,
    temp: tempfile::TempDir,
}

/// One listed pane and the identity of a second, unobserved one.
pub(in crate::cockpit) async fn browser_binding_fixture()
-> (Fixture, [crate::runtime::control::TerminalBindingTarget; 2]) {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let listed = "$71001\t@71002\t%71003\t71004\t0\t\t\t10\t0\tsession\twindow\tListed\tzsh\t/tmp";
    let missing =
        "$72001\t@72002\t%72003\t72004\t0\t\t\t10\t0\tsession\twindow\tMissing\tzsh\t/tmp";
    fixture.observe_rows(&[listed], &[]).await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let targets = [listed, missing].map(|row| {
        identity::Row::parse(&admission.generation, row.as_bytes())
            .unwrap()
            .identity
            .binding_target()
    });
    (fixture, targets)
}

impl Fixture {
    fn new(pins: Vec<ProvenVersion>) -> Self {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let directory = Directory::fixture(temp.path());
        let listener = UnixListener::bind(temp.path().join("s")).unwrap();
        let fake = Arc::new(Fake::default());
        let adapter = Adapter::new(
            directory.clone(),
            fake.clone(),
            Box::leak(pins.into_boxed_slice()),
        )
        .unwrap();
        Self {
            adapter,
            fake,
            directory,
            listener,
            temp,
        }
    }

    fn normal(restricted: bool) -> Self {
        Self::new(vec![pin(CLIENT, SERVER, restricted)])
    }

    async fn admit(&self) {
        let pending = self.adapter.prepare_admission("s").await.unwrap();
        self.fake.enqueue(Response::Generation {
            socket: None,
            version: SERVER,
        });
        self.adapter.confirm_admission(pending).await.unwrap();
    }

    /// One observation pass over `rows`; `tails` answers the tailed agents,
    /// each with a pane that is in no mode at the capture.
    async fn observe_rows(&self, rows: &[&str], tails: &[&str]) {
        self.fake.enqueue(Response::Rows(
            rows.iter().map(|row| (*row).to_owned()).collect(),
        ));
        for tail in tails {
            self.fake.enqueue(Response::Proven(format!("0\n{tail}\n")));
        }
        self.adapter.refresh().await;
    }

    async fn observe(&self, row: &str, tail: Option<&str>) -> Pane {
        self.observe_rows(&[row], tail.as_slice()).await;
        self.pane(row)
    }

    fn pane(&self, row: &str) -> Pane {
        let admission = self.adapter.registry.live().pop().unwrap();
        let row = identity::Row::parse(&admission.generation, row.as_bytes()).unwrap();
        let token = identity::token(&self.adapter.key, &row.identity);
        self.adapter.resolve_pane(token).unwrap()
    }
}

// L2/L3 mutations: give padded IDs distinct keys, accept an unobserved
// identity, use the persisted socket path as a connection target, or keep
// the old cwd instead of reading a guarded list.
#[tokio::test]
async fn binding_observes_canonical_tmux_identity_through_admission() {
    use crate::runtime::control::TerminalBindingTarget;

    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let parse = |row: &str| identity::Row::parse(&admission.generation, row.as_bytes()).unwrap();
    let raw = parse(ROW);
    let target = raw.identity.binding_target();
    let padded = parse(&ROW.replacen("$1\t@2\t%3\t40", "$001\t@002\t%003\t0040", 1));
    assert_eq!(
        padded.identity.binding_target().target_key().unwrap(),
        target.target_key().unwrap()
    );
    let actual = fixture.temp.path().canonicalize().unwrap().join("s");
    let mut foreign = target.clone();
    let TerminalBindingTarget::Tmux { generation, .. } = &mut foreign else {
        unreachable!()
    };
    assert_eq!(std::path::Path::new(&generation.socket_path), actual);
    generation.socket_path = fixture
        .temp
        .path()
        .join("unadmitted")
        .to_str()
        .unwrap()
        .into();
    let _unadmitted = UnixListener::bind(&generation.socket_path).unwrap();
    let before = fixture.fake.attempts();
    assert_eq!(
        fixture.adapter.binding_observation(&foreign).await,
        Err(Refusal::NotAdmitted)
    );
    assert_eq!(fixture.fake.attempts(), before);

    fixture.fake.enqueue(Response::Rows(vec![
        ROW.replace("/tmp", "/fixture/new-cwd"),
    ]));
    assert_eq!(
        fixture.adapter.binding_observation(&target).await.unwrap(),
        Some((target.clone(), Some("/fixture/new-cwd".into()))),
    );
    fixture.fake.enqueue(Response::Rows(vec![ROW_B.into()]));
    assert_eq!(
        fixture.adapter.binding_observation(&target).await.unwrap(),
        None
    );
}

/// An exited pane has neither a live binding observation nor a candidate code.
#[tokio::test]
async fn dead_tmux_pane_has_no_binding_observation_or_candidate() {
    use crate::cockpit::{
        assoc::Current,
        binding::{Candidates, DisplayIndex},
    };

    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let target = identity::Row::parse(&admission.generation, ROW_B.as_bytes())
        .unwrap()
        .identity
        .binding_target();
    let dead = ROW_B.replacen("\t41\t0\t\t", "\t41\t1\t0\t", 1);
    let index = DisplayIndex::default();
    let candidates = Candidates::default();
    for (row, live) in [(ROW_B, true), (dead.as_str(), false)] {
        fixture.fake.enqueue(Response::Rows(vec![row.into()]));
        assert_eq!(
            fixture.adapter.binding_observation(&target).await.unwrap(),
            live.then(|| (target.clone(), Some("/tmp".into())))
        );

        fixture.observe_rows(&[row], &[]).await;
        let rows = fixture
            .adapter
            .overview_with_bindings(&Current::default(), Some((&index, &candidates)));
        let pane = rows.iter().find(|row| row["kind"] == "terminal").unwrap();
        assert_eq!(pane.get("candidate_code").is_some(), live, "{pane}");
    }
}

// Rule 2 mutations (tmux): call a socket file that remains after its server
// ended "present" without the connect check, so it can never be cleared;
// call a socket that still answers "gone"; or send a tmux command to an
// unadmitted socket. Control: really gone twice sends exactly one Clear.
#[tokio::test]
async fn unbind_clears_a_tmux_target_only_when_no_server_answers() {
    use crate::cockpit::{binding::rrxd_fixture::Rrxd, local_socket::Reply};
    use crate::runtime::control::TerminalBindingTarget;

    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let mut target = identity::Row::parse(&admission.generation, ROW.as_bytes())
        .unwrap()
        .identity
        .binding_target();
    let path = fixture.temp.path().join("ended");
    let TerminalBindingTarget::Tmux { generation, .. } = &mut target else {
        unreachable!()
    };
    generation.socket_path = path.to_str().unwrap().into();
    let server = UnixListener::bind(&path).unwrap();
    let before = fixture.fake.attempts();
    assert_eq!(
        fixture.adapter.binding_observation(&target).await,
        Err(Refusal::NotAdmitted)
    );

    let mut rrxd = Rrxd::start().await;
    let (id, version) = rrxd.set(target.clone()).await;
    rrxd.serve(State::with_tmux(fixture.adapter.clone())).await;
    let reply = rrxd.unbind(id, version, |_| {}).await;
    assert!(matches!(
        &reply,
        Reply::BindingRefused { reason } if reason == "target_unavailable"
    ));

    // The server ends; its socket file stays and answers no connection.
    drop(server);
    assert!(path.symlink_metadata().is_ok());
    for _ in 0..2 {
        assert_eq!(fixture.adapter.binding_observation(&target).await, Ok(None));
    }
    let reply = rrxd
        .unbind(id, version, |prompt| {
            assert!(prompt.text.contains("\"target\": \"gone\""));
        })
        .await;
    assert!(matches!(reply, Reply::BindingChanged { id: cleared, .. } if cleared == id));
    assert_eq!(rrxd.clears(), 1);
    assert_eq!(fixture.fake.attempts(), before);
}

// T-SOCK mutation: accept the server's path without comparing it to the lstat path.
#[tokio::test]
async fn t_sock_foreign_bind_path_never_registers() {
    let fixture = Fixture::normal(false);
    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    fixture.fake.enqueue(Response::Generation {
        socket: Some("/tmp/somewhere/s"),
        version: SERVER,
    });
    assert_eq!(
        fixture.adapter.confirm_admission(ticket).await.err(),
        Some(Refusal::ExcludedForeign)
    );
    fixture.adapter.refresh().await;
    assert_eq!(fixture.fake.count(), 1);
}

// Mutations: ignore the entry timestamp in Socket equality, use ctime when
// birth time is available, or omit the metadata timestamp in Directory::entry.
#[tokio::test]
async fn t_sock_reused_inode_with_different_entry_time_refuses_before_spawn() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let mut previous = (*fixture.adapter.registry.live().pop().unwrap()).clone();
    let metadata = fixture.temp.path().join("s").symlink_metadata().unwrap();
    previous.socket.entry_time = match metadata.created() {
        Ok(birth) => {
            assert_eq!(previous.socket.entry_time, EntryTime::Birth(birth));
            EntryTime::Birth(birth - Duration::from_secs(1))
        }
        Err(_) => {
            assert_eq!(
                previous.socket.entry_time,
                EntryTime::Change(metadata.ctime(), metadata.ctime_nsec()),
            );
            EntryTime::Change(metadata.ctime() - 1, metadata.ctime_nsec())
        }
    };
    let previous = Arc::new(previous);
    let attempts = fixture.fake.attempts();
    fixture.fake.enqueue(Response::Proven(String::new()));
    assert_eq!(
        fixture
            .adapter
            .guarded(previous.clone(), Template::List(&previous.generation))
            .await,
        Err(Refusal::TargetStale)
    );
    assert_eq!(fixture.fake.attempts(), attempts);
    assert!(!fixture.adapter.registry.current(previous.id));
}

// Mutation: return empty success for a missing slot or an inactive slot.
#[tokio::test]
async fn t_unadmit_reports_no_admission() {
    let fixture = Fixture::normal(false);
    let state = State::with_tmux(fixture.adapter.clone());
    assert_eq!(state.unadmit("s").await, Err(Refusal::NotAdmitted));
    drop(fixture.adapter.prepare_admission("s").await.unwrap());
    assert_eq!(state.unadmit("s").await, Err(Refusal::NotAdmitted));
    fixture.admit().await;
    assert!(state.unadmit("s").await.unwrap().is_empty());
    assert_eq!(state.unadmit("s").await, Err(Refusal::NotAdmitted));
}

// Mutations: cancel first contact when the CLI drops, clear its slot without
// an admission_failed reason, or hide that reason when the socket disappears.
#[tokio::test]
async fn t_admit_disconnect_leaves_outcome_in_listing() {
    use crate::cockpit::local_socket::{self, AdmissionAnswer, LocalSocket, Reply, Request};
    use tokio::time::{sleep, timeout};

    let deadline = Duration::from_secs(5);
    for (version, remove_socket, expected_state, expected_reason) in [
        ("3.9", false, "not_admitted", Some("admission_failed")),
        (SERVER, true, "not_admitted", Some("admission_failed")),
        (SERVER, false, "admitted", None),
    ] {
        let fixture = Fixture::normal(false);
        fixture.adapter.refresh().await;
        let store = fixture.temp.path().join("r");
        let socket = LocalSocket::bind(&store).await.unwrap();
        let state = State::with_tmux(fixture.adapter.clone());
        let serve = tokio::spawn(async move { socket.run(34567, &state).await });
        let release = fixture.fake.pause(Response::Generation {
            socket: None,
            version,
        });
        let mut peer = local_socket::connect(&store, &Request::Admit { name: "s".into() })
            .await
            .unwrap();
        assert!(matches!(
            local_socket::receive(&mut peer).await.unwrap(),
            Reply::ConfirmAdmission
        ));
        local_socket::send(&mut peer, &AdmissionAnswer { confirmed: true })
            .await
            .unwrap();
        timeout(deadline, fixture.fake.entered.notified())
            .await
            .unwrap();
        drop(peer);
        if remove_socket {
            fs::remove_file(fixture.temp.path().join("s")).unwrap();
            fixture.adapter.refresh().await;
            assert!(fixture.adapter.overview().is_empty());
        }
        release.send(()).unwrap();
        timeout(deadline, async {
            loop {
                if fixture.adapter.overview().iter().any(|row| {
                    row["kind"] == "tmux_server"
                        && row["server"] == "s"
                        && row["state"] == expected_state
                        && row["reason"].as_str() == expected_reason
                }) {
                    break;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the listing reflects the confirmed query's outcome");
        serve.abort();
        assert!(serve.await.unwrap_err().is_cancelled());
    }
}

// T-ADMIT mutations: first contact before confirmation, skip locked ticket
// commit, accept a late registration, or report revocation with a child live.
#[tokio::test]
async fn t_admit_first_contact_is_ordered_against_unadmit() {
    let fixture = Fixture::normal(false);
    let state = State::with_tmux(fixture.adapter.clone());
    fixture.adapter.refresh().await;
    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    assert_eq!(fixture.fake.count(), 0);
    drop(ticket);
    assert_eq!(fixture.fake.count(), 0);

    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    state.unadmit("s").await.unwrap();
    assert_eq!(
        fixture.adapter.confirm_admission(ticket).await.err(),
        Some(Refusal::AdmissionExpired)
    );
    assert_eq!(fixture.fake.count(), 0);

    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    let release = fixture.fake.pause(Response::Generation {
        socket: None,
        version: SERVER,
    });
    let adapter = fixture.adapter.clone();
    let admitting = tokio::spawn(async move { adapter.confirm_admission(ticket).await });
    fixture.fake.entered.notified().await;
    // Poll once under the real State path, deterministically reaching the
    // locked revocation and then its in-flight barrier.
    let mut revoke = std::pin::pin!(state.unadmit("s"));
    assert!(futures_util::poll!(&mut revoke).is_pending());
    release.send(()).unwrap();
    revoke.await.unwrap();
    assert_eq!(
        admitting.await.unwrap().err(),
        Some(Refusal::AdmissionExpired)
    );
    fixture.adapter.refresh().await;
    assert_eq!(fixture.fake.count(), 1);
}

// T-ADMIT mutations: drop the admission check from the locked commit
// (`Registry::commit`), or move the per-command lstat after the commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t_admit_unadmit_after_lstat_before_commit_spawns_nothing() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let state = State::with_tmux(fixture.adapter.clone());
    let count = fixture.fake.count();
    // The hook holds `prepare` after its lstat, in the executable recheck.
    let (reached, resume) = Fake::hold(&fixture.fake.hold_executable);
    let adapter = fixture.adapter.clone();
    let preparing = tokio::task::spawn_blocking(move || adapter.prepare_input(pane, b"x"));
    reached.await.unwrap();
    state.unadmit("s").await.unwrap();
    resume.send(()).unwrap();
    let start = preparing.await.unwrap().unwrap();
    assert_eq!(start().err(), Some(Refusal::TargetStale));
    assert_eq!(fixture.fake.count(), count);
}

// T-ADMIT mutations: take the flight after the spawn instead of at the
// commit, release the flight when the client is launched rather than when it
// has been waited for, complete unadmit without its flight barrier, or
// register a first contact whose admission was revoked while its client ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t_admit_unadmit_between_commit_and_spawn_waits_for_the_child() {
    let fixture = Fixture::normal(false);
    let state = State::with_tmux(fixture.adapter.clone());
    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    // The launched child is held at its own gate after the spawn returns.
    let release = fixture.fake.pause(Response::Generation {
        socket: None,
        version: SERVER,
    });
    let (reached, resume) = Fake::hold(&fixture.fake.hold_spawn);
    let adapter = fixture.adapter.clone();
    let admitting = tokio::spawn(async move { adapter.confirm_admission(ticket).await });
    reached.await.unwrap();
    let mut revoke = std::pin::pin!(state.unadmit("s"));
    assert!(futures_util::poll!(&mut revoke).is_pending());
    resume.send(()).unwrap();
    fixture.fake.entered.notified().await;
    assert_eq!(fixture.fake.count(), 1);
    // Give first contact time to return from the spawn and start waiting,
    // so a flight released at the launch would already be gone.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    // Launched and still running: unadmit waits, nothing is registered.
    assert!(futures_util::poll!(&mut revoke).is_pending());
    assert!(fixture.adapter.registry.live().is_empty());
    release.send(()).unwrap();
    revoke.await.unwrap();
    assert_eq!(
        admitting.await.unwrap().err(),
        Some(Refusal::AdmissionExpired)
    );
    assert!(fixture.adapter.registry.live().is_empty());
    assert_eq!(fixture.fake.count(), 1);

    // The same order for a later command: the committed input still runs
    // to its end, and unadmit completes only after it.
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let count = fixture.fake.count();
    let release = fixture.fake.pause(Response::Proven(String::new()));
    let start = fixture.adapter.prepare_input(pane, b"x").unwrap();
    let (reached, resume) = Fake::hold(&fixture.fake.hold_spawn);
    let starting = tokio::task::spawn_blocking(start);
    reached.await.unwrap();
    let mut revoke = std::pin::pin!(state.unadmit("s"));
    assert!(futures_util::poll!(&mut revoke).is_pending());
    resume.send(()).unwrap();
    let mut running = starting.await.unwrap().unwrap();
    assert_eq!(fixture.fake.count(), count + 1);
    assert!(futures_util::poll!(&mut revoke).is_pending());
    release.send(()).unwrap();
    revoke.await.unwrap();
    assert_eq!(running.wait().await, Outcome::AcceptedByTmux);
    assert_eq!(fixture.fake.count(), count + 1);
}

// T-ADMIT mutations: omit the per-command filesystem recheck, bypass the
// locked commit after preparation, or wait on no in-flight client at unadmit.
#[tokio::test]
async fn t_admit_later_commands_recheck_and_drain() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let stale_start = fixture.adapter.prepare_input(pane, b"x").unwrap();
    let count = fixture.fake.count();
    let state = State::with_tmux(fixture.adapter.clone());
    let release = fixture.fake.pause(Response::Proven(String::new()));
    let mut running = fixture.adapter.prepare_input(pane, b"a").unwrap()().unwrap();
    let mut revoke = std::pin::pin!(state.unadmit("s"));
    assert!(futures_util::poll!(&mut revoke).is_pending());
    assert_eq!(fixture.fake.count(), count + 1);
    release.send(()).unwrap();
    revoke.await.unwrap();
    assert_eq!(running.wait().await, Outcome::AcceptedByTmux);
    assert_eq!(stale_start().err(), Some(Refusal::TargetStale));
    assert_eq!(fixture.fake.count(), count + 1);

    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let count = fixture.fake.count();
    fs::set_permissions(fixture.temp.path(), fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        fixture.adapter.prepare_input(pane, b"x").err(),
        Some(Refusal::TargetStale)
    );
    fs::set_permissions(fixture.temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!fixture.adapter.pane_current(pane));
    assert_eq!(fixture.fake.count(), count);

    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    // Renaming the old socket preserves its inode and makes the replacement
    // inode deterministically different while the original listener is live.
    fs::rename(
        fixture.temp.path().join("s"),
        fixture.temp.path().join("old"),
    )
    .unwrap();
    let _replacement = UnixListener::bind(fixture.temp.path().join("s")).unwrap();
    assert!(fixture.directory.socket("old").is_ok());
    assert!(fixture.listener.local_addr().is_ok());
    let count = fixture.fake.count();
    assert_eq!(
        fixture.adapter.capture(pane).await.err(),
        Some(Refusal::TargetStale)
    );
    assert_eq!(fixture.fake.count(), count);
}

// T-ADMIT mutations: expire the admission on a pane refusal, keep it after
// a generation refusal, send a later command after expiry, or clear the
// expired reason on unadmit.
#[tokio::test]
async fn t_admit_pane_refusal_keeps_the_generation_and_generation_refusal_expires_it() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    fixture
        .observe_rows(&[ROW, ROW_B], &["ordinary output"])
        .await;
    let (pane, other) = (fixture.pane(ROW), fixture.pane(ROW_B));

    fixture.fake.enqueue(Response::RefusedPane);
    let mut running = fixture.adapter.prepare_input(pane, b"x").unwrap()().unwrap();
    assert_eq!(running.wait().await, Outcome::Refused(Refusal::TargetStale));
    assert!(fixture.adapter.registry.current(pane.admission));
    fixture.fake.enqueue(Response::RefusedPane);
    assert_eq!(
        fixture.adapter.capture(pane).await.err(),
        Some(Refusal::TargetStale)
    );
    assert!(fixture.adapter.registry.current(pane.admission));
    fixture.fake.enqueue(Response::Proven(String::new()));
    let mut running = fixture.adapter.prepare_input(other, b"y").unwrap()().unwrap();
    assert_eq!(running.wait().await, Outcome::AcceptedByTmux);

    fixture.fake.enqueue(Response::RefusedGeneration);
    let mut running = fixture.adapter.prepare_input(other, b"z").unwrap()().unwrap();
    assert_eq!(running.wait().await, Outcome::Refused(Refusal::TargetStale));
    assert!(!fixture.adapter.registry.current(pane.admission));
    let count = fixture.fake.count();
    assert_eq!(
        fixture.adapter.prepare_input(other, b"z").err(),
        Some(Refusal::TargetStale)
    );
    assert_eq!(
        fixture.adapter.capture(pane).await.err(),
        Some(Refusal::TargetStale)
    );
    fixture.adapter.refresh().await;
    assert_eq!(fixture.fake.count(), count);
    State::with_tmux(fixture.adapter.clone())
        .unadmit("s")
        .await
        .unwrap();
    let overview = fixture.adapter.overview();
    let server = overview
        .iter()
        .find(|item| item["kind"] == "tmux_server")
        .unwrap();
    assert_eq!(server["state"], "not_admitted");
    assert_eq!(server["reason"], "expired");
}

// T-ADMIT mutations: share the registry or the token key with a restarted
// adapter, or let it observe before a new admission.
#[tokio::test]
async fn t_admit_restart_with_a_live_admission_sends_nothing() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    // The old adapter is live up to the restart.
    assert!(fixture.adapter.registry.current(pane.admission));
    assert!(fixture.adapter.pane_current(pane));
    let count = fixture.fake.count();
    let restart = Adapter::new(
        fixture.directory.clone(),
        fixture.fake.clone(),
        fixture.adapter.pins,
    )
    .unwrap();
    restart.refresh().await;
    assert_eq!(
        restart.resolve_pane(pane.identity),
        Err(Refusal::TargetStale)
    );
    assert_eq!(
        restart.prepare_input(pane, b"x").err(),
        Some(Refusal::TargetStale)
    );
    assert_eq!(
        restart.capture(pane).await.err(),
        Some(Refusal::TargetStale)
    );
    assert!(
        restart
            .overview()
            .iter()
            .all(|item| item["kind"] != "terminal")
    );
    assert_eq!(fixture.fake.count(), count);

    // After its own admission the restarted adapter observes the same pane
    // under a token of its own key; the old token still resolves nothing.
    let ticket = restart.prepare_admission("s").await.unwrap();
    fixture.fake.enqueue(Response::Generation {
        socket: None,
        version: SERVER,
    });
    restart.confirm_admission(ticket).await.unwrap();
    fixture.fake.enqueue(Response::Rows(vec![ROW.into()]));
    fixture
        .fake
        .enqueue(Response::Proven("0\nordinary output\n".into()));
    restart.refresh().await;
    let admission = restart.registry.live().pop().unwrap();
    let row = identity::Row::parse(&admission.generation, ROW.as_bytes()).unwrap();
    let fresh = identity::token(&restart.key, &row.identity);
    assert_ne!(fresh, pane.identity);
    let renewed = restart.resolve_pane(fresh).unwrap();
    assert_eq!(renewed.admission, admission.id);
    assert_eq!(
        restart.resolve_pane(pane.identity),
        Err(Refusal::TargetStale)
    );
    assert_eq!(
        restart.prepare_input(pane, b"x").err(),
        Some(Refusal::TargetStale)
    );
    fixture.fake.enqueue(Response::Proven(String::new()));
    let mut running = restart.prepare_input(renewed, b"x").unwrap()().unwrap();
    assert_eq!(running.wait().await, Outcome::AcceptedByTmux);
}

/// The single value of the record item `name`: exactly one line in the body
/// names the item, in the form ``- <name>: `<value>` ``.
fn record_item<'a>(body: &[&'a str], name: &str) -> Result<&'a str, String> {
    let lowered = name.to_ascii_lowercase();
    let mut lines = body.iter().copied().filter(|line| {
        line.trim_start()
            .trim_start_matches(['-', '*', '+'])
            .trim_start()
            .to_ascii_lowercase()
            .starts_with(&lowered)
    });
    let line = lines
        .next()
        .ok_or_else(|| format!("the record lacks `{name}`"))?;
    if lines.next().is_some() {
        return Err(format!("the record names `{name}` more than once"));
    }
    line.strip_prefix(&format!("- {name}: `"))
        .and_then(|value| value.strip_suffix('`'))
        .filter(|value| !value.contains('`'))
        .ok_or_else(|| format!("`{name}` is not one code span"))
}

/// The proven-pin index row names a verification record for the same pair,
/// flag and digest, with the commit the record was collected on. The row and
/// the record's section are each unique, and each record item appears once.
fn pin_evidence(index: &str, entry: &ProvenVersion) -> Result<(), String> {
    let prefix = format!(
        "| `{}` | `{}` | `{}` | `{}` | ",
        entry.client, entry.server, entry.restricted_input, entry.limits_digest
    );
    let mut cells = index.lines().filter_map(|line| line.strip_prefix(&prefix));
    let cell = cells.next().ok_or("no index row for the pin")?;
    if cells.next().is_some() {
        return Err("more than one index row for the pin".into());
    }
    let id = cell
        .strip_suffix(" |")
        .and_then(|cell| cell.strip_prefix('`'))
        .and_then(|cell| cell.strip_suffix('`'))
        .filter(|id| {
            id.strip_prefix("E-").is_some_and(|rest| {
                !rest.is_empty()
                    && rest
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        })
        .ok_or("the evidence cell does not name a record")?;
    // Any heading level that names the id counts, so a second section of
    // the same id cannot hide behind another level.
    let headings = index
        .lines()
        .enumerate()
        .filter(|(_, line)| line.starts_with('#') && line.trim_start_matches('#').trim() == id)
        .collect::<Vec<_>>();
    let [(start, heading)] = headings[..] else {
        return Err(format!("{} sections name the record", headings.len()));
    };
    if heading != format!("### {id}") {
        return Err("the record heading is not a level-3 heading".into());
    }
    let body: Vec<_> = index
        .lines()
        .skip(start + 1)
        .take_while(|line| !line.starts_with('#'))
        .collect();
    for (name, expected) in [
        ("Client", entry.client.to_owned()),
        ("Server", entry.server.to_owned()),
        ("Restricted input", entry.restricted_input.to_string()),
        ("Limits digest", entry.limits_digest.to_owned()),
    ] {
        let value = record_item(&body, name)?;
        if value != expected {
            return Err(format!("the record's `{name}` is `{value}`"));
        }
    }
    let commit = record_item(&body, "Commit")?;
    if commit.len() == 40
        && commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err("the record names no commit".into())
    }
}

// T-PROVEN mutations: accept independently known client/server versions,
// ignore the limits digest, or allow out-of-set bytes to spawn.
#[tokio::test]
async fn t_proven_requires_a_pair_digest_and_the_restricted_byte_set() {
    let fixture = Fixture::new(vec![
        pin(CLIENT, "3.9", false),
        pin("tmux 3.9", SERVER, false),
    ]);
    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    fixture.fake.enqueue(Response::Generation {
        socket: None,
        version: SERVER,
    });
    assert_eq!(
        fixture.adapter.confirm_admission(ticket).await.err(),
        Some(Refusal::UnsupportedVersion)
    );
    assert_eq!(fixture.fake.count(), 1);

    let fixture = Fixture::new(vec![ProvenVersion {
        limits_digest: "digest of a different build",
        ..pin(CLIENT, SERVER, false)
    }]);
    assert_eq!(
        fixture.adapter.prepare_admission("s").await.err(),
        Some(Refusal::ClientUnsupported)
    );
    assert_eq!(fixture.fake.count(), 0);

    let fixture = Fixture::normal(true);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let before = fixture.fake.count();
    assert_eq!(
        fixture.adapter.prepare_input(pane, &[b'a', 0x7f]).err(),
        Some(Refusal::InputBytesUnsupported)
    );
    assert_eq!(fixture.fake.count(), before);
    fixture.fake.enqueue(Response::Proven(String::new()));
    let mut running = fixture
        .adapter
        .prepare_input(pane, &[0, b'\n', b'~'])
        .unwrap()()
    .unwrap();
    assert_eq!(running.wait().await, Outcome::AcceptedByTmux);

    let index = include_str!("../../../../../doc/verification/issue-120.md");
    for entry in TMUX_PROVEN_VERSIONS {
        assert_eq!(entry.limits_digest, limits_digest(entry.restricted_input));
        pin_evidence(index, entry).unwrap();
    }
}

// T-PROVEN mutations: accept an empty evidence cell, a record of another
// digest or pair, a reference to a missing record, or a record without its
// commit; accept a second value of an item beside the pinned one (`contains`
// in place of one-per-item), a second section or index row for the same id.
#[test]
fn t_proven_pin_index_names_a_matching_record() {
    let entry = pin(CLIENT, SERVER, false);
    let digest = entry.limits_digest;
    let row = |evidence: &str| {
        format!("| `{CLIENT}` | `{SERVER}` | `false` | `{digest}` | {evidence} |\n")
    };
    let record = |id: &str, server: &str, digest: &str, commit: &str| {
        format!(
            "\n### {id}\n\n- Client: `{CLIENT}`\n- Server: `{server}`\n\
             - Restricted input: `false`\n- Limits digest: `{digest}`\n- Commit: `{commit}`\n"
        )
    };
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let valid = row("`E-1`") + &record("E-1", SERVER, digest, commit);
    assert_eq!(pin_evidence(&valid, &entry), Ok(()));
    let other_digest = "0".repeat(64);
    let other_commit = "fedcba9876543210fedcba9876543210fedcba98";
    let conflicting_digest = valid.clone() + &format!("- Limits digest: `{other_digest}`\n");
    let conflicting_bullet = valid.clone() + &format!("* Limits digest: `{other_digest}`\n");
    let conflicting_server = valid.clone() + "- Server: `3.9`\n";
    let conflicting_commit = valid.clone() + &format!("- Commit: `{other_commit}`\n");
    let other_record = record("E-1", SERVER, &other_digest, commit);
    let second_section = valid.clone() + &other_record;
    let second_level = valid.clone() + &other_record.replacen("### ", "#### ", 1);
    let second_row = valid.clone() + &row("`E-2`") + &record("E-2", SERVER, digest, commit);
    let spans = format!("`{digest}` `{other_digest}`");
    let two_spans = row("`E-1`") + &record("E-1", SERVER, &spans[1..spans.len() - 1], commit);
    for invalid in [
        row("") + &record("E-1", SERVER, digest, commit),
        row("see the run log") + &record("E-1", SERVER, digest, commit),
        row("`E-1`") + &record("E-1", SERVER, &other_digest, commit),
        row("`E-1`") + &record("E-1", "3.9", digest, commit),
        row("`E-2`") + &record("E-1", SERVER, digest, commit),
        row("`E-1`") + &record("E-1", SERVER, digest, ""),
        record("E-1", SERVER, digest, commit),
        conflicting_digest,
        conflicting_bullet,
        conflicting_server,
        conflicting_commit,
        second_section,
        second_level,
        second_row,
        two_spans,
    ] {
        assert!(pin_evidence(&invalid, &entry).is_err(), "{invalid}");
    }
}

// T-UNKNOWN mutation: claim acceptance after client loss or resend the frame.
#[tokio::test]
async fn t_unknown_stops_the_client_and_issues_no_retry() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let count = fixture.fake.count();
    fixture.fake.enqueue(Response::Lost);
    let mut child = fixture.adapter.prepare_input(pane, b"x").unwrap()().unwrap();
    assert_eq!(child.wait().await, Outcome::Unknown);
    assert_eq!(fixture.fake.count(), count + 1);
    assert_eq!(fixture.fake.stopped.load(Ordering::SeqCst), 1);
}

// T-UNKNOWN mutations: report a launch error as unknown or accepted, retry
// the launch, keep the flight after it, expire the admission on it, or
// register a first contact whose launch failed.
#[tokio::test]
async fn t_unknown_launch_error_is_a_refusal_without_resend() {
    let fixture = Fixture::normal(false);
    let state = State::with_tmux(fixture.adapter.clone());
    // First contact: nothing launched, nothing registered, no retry.
    let ticket = fixture.adapter.prepare_admission("s").await.unwrap();
    fixture.fake.enqueue(Response::SpawnError);
    assert_eq!(
        fixture.adapter.confirm_admission(ticket).await.err(),
        Some(Refusal::SocketUnavailable)
    );
    assert_eq!((fixture.fake.count(), fixture.fake.attempts()), (0, 1));
    assert!(fixture.adapter.registry.live().is_empty());

    // The slot is free again; later commands refuse without a client.
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let (count, attempts) = (fixture.fake.count(), fixture.fake.attempts());
    fixture.fake.enqueue(Response::SpawnError);
    assert_eq!(
        fixture.adapter.prepare_input(pane, b"x").unwrap()().err(),
        Some(Refusal::Unavailable)
    );
    // Not a refusal of the generation: the admission stays.
    assert!(fixture.adapter.registry.current(pane.admission));
    fixture.fake.enqueue(Response::SpawnError);
    assert_eq!(
        fixture.adapter.capture(pane).await.err(),
        Some(Refusal::Unavailable)
    );
    assert_eq!(
        (fixture.fake.count(), fixture.fake.attempts()),
        (count, attempts + 2)
    );
    // No flight is left behind, so unadmit completes; an extra launch would
    // find no queued reply and fail the test.
    state.unadmit("s").await.unwrap();
    assert_eq!(fixture.fake.attempts(), attempts + 2);
}

// T-STALE mutations: omit a pane/generation field or the process key from
// the HMAC, accept a snapshot after the identity disappeared.
#[tokio::test]
async fn t_stale_tokens_and_inflight_snapshot() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let observed = fixture.adapter.observed(pane).unwrap();
    let mut changed = observed.row.identity.clone();
    changed.generation.start_time = "201".into();
    assert_eq!(
        fixture
            .adapter
            .resolve_pane(identity::token(&fixture.adapter.key, &changed)),
        Err(Refusal::TargetStale)
    );
    changed = observed.row.identity.clone();
    changed.pane_id = "%4".into();
    assert_eq!(
        fixture
            .adapter
            .resolve_pane(identity::token(&fixture.adapter.key, &changed)),
        Err(Refusal::TargetStale)
    );
    let mut key = fixture.adapter.key;
    key[0] ^= 1;
    assert_eq!(
        fixture
            .adapter
            .resolve_pane(identity::token(&key, &observed.row.identity)),
        Err(Refusal::TargetStale)
    );

    let previous = fixture.fake.count();
    let release = fixture
        .fake
        .pause(Response::Proven("80\t24\t0\t0\t0\t0\nold screen\n".into()));
    let mut capture = std::pin::pin!(fixture.adapter.capture(pane));
    // The recheck runs on a blocking thread before the launch.
    while fixture.fake.count() == previous {
        assert!(futures_util::poll!(&mut capture).is_pending());
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    assert_eq!(fixture.fake.count(), previous + 1);
    let replacement = ROW.replacen("%3\t40", "%3\t41", 1);
    fixture.observe(&replacement, Some("ordinary output")).await;
    release.send(()).unwrap();
    assert_eq!(capture.await.err(), Some(Refusal::TargetStale));
}

// T-INFER mutations: retain screen text, keep a prior match after a new
// observation finds no rule, or use text older than the last non-empty lines.
#[tokio::test]
async fn t_infer_replaces_the_previous_visible_match() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let prompt = "Would you like to run the following command?";
    let marker = "synthetic visible-only text";
    fixture
        .observe(ROW, Some(&format!("{marker}\n{prompt}")))
        .await;
    let overview = fixture.adapter.overview();
    let pane = overview
        .iter()
        .find(|item| item["kind"] == "terminal")
        .unwrap();
    assert_eq!(pane["state"]["is"], "inferred");
    assert_eq!(pane["state"]["value"], "waiting_for_human");
    assert_eq!(pane["state"]["rule_id"], "codex_command_confirmation");
    assert!(pane["state"]["observed_at_ms"].is_number());
    assert!(!pane.to_string().contains(marker));
    assert!(!pane.to_string().contains(prompt));
    let answered = format!("{prompt}\nanswer recorded");
    fixture.observe(ROW, Some(&answered)).await;
    assert!(
        fixture
            .adapter
            .overview()
            .iter()
            .all(|item| item["state"]["rule_id"].is_null())
    );
    let out_of_window = format!(
        "{prompt}\n{}Press enter to confirm or esc to cancel",
        "later\n".repeat(crate::cockpit::limits::COCKPIT_TAIL_LINES)
    );
    fixture.observe(ROW, Some(&out_of_window)).await;
    let overview = fixture.adapter.overview();
    let pane = overview
        .iter()
        .find(|item| item["kind"] == "terminal")
        .unwrap();
    assert_eq!(pane["state"]["is"], "unknown");
    assert!(pane["state"].get("rule_id").is_none());

    let pane = fixture.observe(ROW, Some(prompt)).await;
    fixture.fake.enqueue(Response::Lost);
    fixture.adapter.refresh().await;
    let overview = fixture.adapter.overview();
    let row = overview
        .iter()
        .find(|item| item["kind"] == "terminal")
        .unwrap();
    assert_eq!(row["state"]["reason"], "observation_unavailable");
    assert!(row["target_token"].is_null());
    assert_eq!(
        fixture.adapter.resolve_pane(pane.identity),
        Err(Refusal::TargetStale)
    );
}

// PANEFMT mutations: accept a row without this call's marker, keep the other
// rows of a listing that holds one, accept surplus fields or skip the fixed
// grammar, keep the previous observation, or expire the admission on it.
#[tokio::test]
async fn panefmt_one_bad_row_makes_the_whole_listing_unavailable() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    // A complete, well-formed row of a pane that does not exist. Its command
    // would be tailed if the row were adopted, and no reply is queued.
    let forged = "$1\t@2\t%5\t99\t0\t\t\t10\t0\tsession\twindow\tforged\tclaude\t/tmp";
    let other_call = format!("rrx cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd row\t{forged}");
    let cases = [
        ROW.replacen("/tmp", &format!("/tmp/x\n{forged}"), 1),
        ROW.replacen("title", &format!("t\n{forged}"), 1),
        ROW.replacen("/tmp", &format!("/tmp/x\n{other_call}"), 1),
        ROW.replacen("title", "tab\tinside", 1),
        ROW.replacen("%3", "%3'", 1),
        ROW.replacen("\t0\t", "\t2\t", 1),
    ];
    for bad in cases {
        fixture
            .fake
            .enqueue(Response::Rows(vec![bad.clone(), ROW_B.into()]));
        assert_eq!(
            fixture.adapter.read_panes(&admission).await.err(),
            Some(Refusal::TargetStale),
            "{bad:?}"
        );
    }

    fixture.fake.enqueue(Response::Rows(vec![
        ROW.replacen("/tmp", &format!("/tmp/x\n{forged}"), 1),
        ROW_B.into(),
    ]));
    fixture.adapter.refresh().await;
    assert!(fixture.adapter.registry.current(admission.id));
    let overview = fixture.adapter.overview();
    let terminals: Vec<_> = overview
        .iter()
        .filter(|item| item["kind"] == "terminal")
        .collect();
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0]["title"], "title");
    assert_eq!(terminals[0]["state"]["reason"], "observation_unavailable");
    assert!(terminals[0]["target_token"].is_null());
    assert_eq!(
        fixture.adapter.resolve_pane(pane.identity),
        Err(Refusal::TargetStale)
    );

    // The next proven listing is used again.
    fixture.observe(ROW, Some("ordinary output")).await;

    // Prove that a matching fake still exercises the closed identity template.
    fixture.fake.enqueue(Response::Proven(String::new()));
    let row = identity::Row::parse(&admission.generation, ROW.as_bytes()).unwrap();
    assert!(
        fixture
            .adapter
            .guarded(admission.clone(), Template::Identity(&row.identity))
            .await
            .unwrap()
            .is_empty()
    );
}

// PANEFMT mutations: mark only an existing observation as failed (the first
// listing then looks like an empty server), adopt or tail the forged row of a
// first listing, expire the admission on it, or keep the server unavailable
// after the next proven listing.
#[tokio::test]
async fn panefmt_bad_first_listing_marks_the_server_unavailable() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let server = |fixture: &Fixture| {
        fixture
            .adapter
            .overview()
            .into_iter()
            .find(|item| item["kind"] == "tmux_server")
            .unwrap()
    };
    let count = fixture.fake.count();
    let forged = "$1\t@2\t%5\t99\t0\t\t\t10\t0\tsession\twindow\tforged\tclaude\t/tmp";
    fixture.fake.enqueue(Response::Rows(vec![
        ROW.replacen("/tmp", &format!("/tmp/x\n{forged}"), 1),
        ROW_B.into(),
    ]));
    fixture.adapter.refresh().await;
    // Only the listing ran: the forged claude row was not tailed.
    assert_eq!(fixture.fake.count(), count + 1);
    assert!(fixture.adapter.registry.current(admission.id));
    let row = server(&fixture);
    assert_eq!(row["state"], "admitted");
    assert_eq!(row["reason"], "observation_unavailable");
    let overview = fixture.adapter.overview();
    assert!(overview.iter().all(|item| item["kind"] != "terminal"));
    for line in [ROW, ROW_B, forged] {
        let row = identity::Row::parse(&admission.generation, line.as_bytes()).unwrap();
        let token = identity::token(&fixture.adapter.key, &row.identity);
        assert_eq!(
            fixture.adapter.resolve_pane(token),
            Err(Refusal::TargetStale)
        );
    }

    // The next proven listing restores the server and its panes.
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    assert!(server(&fixture)["reason"].is_null());
    assert!(fixture.adapter.pane_current(pane));
}

// Overview mutations: drop the entries past the terminal budget without the
// partial marker, miscount them, or omit the row's observation time or TTL.
#[tokio::test]
async fn overview_marks_a_partial_terminal_list_and_carries_the_ttl() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    fixture.observe(ROW, Some("ordinary output")).await;
    let overview = fixture.adapter.overview();
    assert!(
        overview
            .iter()
            .all(|item| item["kind"] != "terminals_partial")
    );
    let row = overview
        .iter()
        .find(|item| item["kind"] == "terminal")
        .unwrap();
    assert!(row["observed_at_ms"].is_i64());
    assert_eq!(
        row["observation_ttl_ms"],
        u64::try_from(COCKPIT_OBSERVATION_TTL.as_millis()).unwrap()
    );

    let title = "x".repeat(4096);
    let rows: Vec<String> = (0..64)
        .map(|i| {
            format!(
                "$1\t@2\t%{i}\t{}\t0\t\t\t10\t0\tsession\twindow\t{title}\tzsh\t/tmp",
                100 + i
            )
        })
        .collect();
    let total = rows.len();
    fixture.fake.enqueue(Response::Rows(rows));
    fixture.adapter.refresh().await;
    let overview = fixture.adapter.overview();
    let shown = overview
        .iter()
        .filter(|item| item["kind"] == "terminal")
        .count();
    assert!(shown > 0 && shown < total);
    let last = overview.last().unwrap();
    assert_eq!(last["kind"], "terminals_partial");
    assert_eq!(last["omitted"], total - shown);
    let bytes: usize = overview.iter().map(|item| item.to_string().len() + 1).sum();
    assert!(bytes <= COCKPIT_OVERVIEW_PAGE_BYTES / 2);
}

// B2 r1 M7 mutations: put a binding's full view in its terminal row before
// the other rows are reserved, or upgrade it to the full view when that does
// not fit what is left. A long stale binding then pushes other terminals'
// rows off the page. B2 r1 M8 mutation: send the stored Issue as a number.
#[tokio::test]
async fn a_long_binding_detail_never_displaces_another_terminal_row() {
    use crate::{
        cockpit::{
            assoc::Current,
            binding::{Candidates, DisplayIndex},
        },
        domain::{BindingId, ProjectId},
        runtime::control::{TerminalBinding, TerminalBindingState, WorktreeKey},
    };
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let title = "x".repeat(4096);
    let rows: Vec<String> = (0..64)
        .map(|i| {
            format!(
                "$1\t@2\t%{i}\t{}\t0\t\t\t10\t0\tsession\twindow\t{title}\tzsh\t/tmp",
                100 + i
            )
        })
        .collect();
    fixture.fake.enqueue(Response::Rows(rows.clone()));
    fixture.adapter.refresh().await;
    // Each stored worktree path is longer than a whole terminal row.
    let root = std::path::PathBuf::from(format!("/synthetic/{}", "w".repeat(8192)));
    let mut index = DisplayIndex::default();
    for row in &rows {
        let target = identity::Row::parse(&admission.generation, row.as_bytes())
            .unwrap()
            .identity
            .binding_target();
        index
            .insert(TerminalBinding {
                id: BindingId::new(),
                version: 1,
                project_id: ProjectId::new(),
                goal: None,
                issue: Some(u64::MAX),
                target,
                worktree: WorktreeKey {
                    common_dir: root.join(".git"),
                    git_dir: root.join(".git"),
                    worktree_root: root.clone(),
                    root_dev: 1,
                    root_ino: 2,
                    base_root_commits: Vec::new(),
                },
                state: TerminalBindingState::Live,
                confirmed_at: 0,
                updated_at: 0,
            })
            .unwrap();
    }
    let candidates = Candidates::default();
    let current = Current::default();
    let terminals = |overview: &[serde_json::Value]| -> Vec<serde_json::Value> {
        overview
            .iter()
            .filter(|item| item["kind"] == "terminal")
            .cloned()
            .collect()
    };
    let unbound = DisplayIndex::default();
    let before = terminals(
        &fixture
            .adapter
            .overview_with_bindings(&current, Some((&unbound, &candidates))),
    );
    let overview = fixture
        .adapter
        .overview_with_bindings(&current, Some((&index, &candidates)));
    let after = terminals(&overview);
    assert!(before.len() > 8 && before.len() < rows.len());
    // A brief binding costs a few hundred bytes per row, never a row of its
    // own: at most a few of the rows shown without bindings drop off.
    assert!(
        after.len() + 4 >= before.len(),
        "{} rows with bindings, {} without",
        after.len(),
        before.len()
    );
    for row in &after {
        assert_eq!(row["binding"]["detail"], "overview_byte_limit");
        assert_eq!(row["binding"]["old"]["issue"], u64::MAX.to_string());
    }
    let bytes: usize = overview.iter().map(|item| item.to_string().len() + 1).sum();
    assert!(bytes <= COCKPIT_OVERVIEW_PAGE_BYTES / 2);
}

// B2 r2 M7 mutations: issue a pane's candidate code in the row loop, before
// the later rows are reserved (the code ahead of `append`), or reserve the
// closed pane's binding row after the codes. Where the rows and their
// confirmed values fill the budget exactly, the first code then pushes the
// last row or the closed pane's row off the page.
#[tokio::test]
async fn candidate_codes_never_displace_a_terminal_row_or_its_confirmed_values() {
    use crate::{
        cockpit::{
            assoc::Current,
            binding::{Candidates, DisplayIndex},
            limits::COCKPIT_CANDIDATES,
        },
        domain::{BindingId, ProjectId},
        runtime::control::{
            GhosttyGeneration, TerminalBinding, TerminalBindingState, TerminalBindingTarget,
            WorktreeKey,
        },
    };
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let count = 32;
    // Row 0's title grows by `extra`; the pane ID and so the binding target
    // do not depend on the title.
    let rows = |extra: usize| -> Vec<String> {
        (0..count)
            .map(|i| {
                let title = "x".repeat(2048 + if i == 0 { extra } else { 0 });
                format!(
                    "$1\t@2\t%{i}\t{}\t0\t\t\t10\t0\tsession\twindow\t{title}\tzsh\t/tmp",
                    100 + i
                )
            })
            .collect()
    };
    let target = |row: &str| {
        identity::Row::parse(&admission.generation, row.as_bytes())
            .unwrap()
            .identity
            .binding_target()
    };
    let closed = "$1\t@2\t%999\t999\t0\t\t\t10\t0\tsession\twindow\tclosed\tzsh\t/tmp";
    let mut index = DisplayIndex::default();
    for row in rows(0).iter().map(String::as_str).chain([closed]) {
        index
            .insert(TerminalBinding {
                id: BindingId::new(),
                version: 1,
                project_id: ProjectId::new(),
                goal: None,
                issue: Some(u64::MAX),
                target: target(row),
                worktree: WorktreeKey {
                    common_dir: "/synthetic/.git".into(),
                    git_dir: "/synthetic/.git".into(),
                    worktree_root: "/synthetic".into(),
                    root_dev: 1,
                    root_ino: 2,
                    base_root_commits: Vec::new(),
                },
                state: TerminalBindingState::Live,
                confirmed_at: 0,
                updated_at: 0,
            })
            .unwrap();
    }
    // A registry with no room left issues no code: it measures the rows alone.
    let exhausted = Candidates::default();
    for i in 0..COCKPIT_CANDIDATES {
        exhausted
            .issue(TerminalBindingTarget::Ghostty {
                generation: GhosttyGeneration {
                    pid: 42,
                    start_time: (1, 2),
                    executable_path: "/fixture/ghostty".into(),
                    version: "1.2.3".into(),
                },
                terminal_id: format!("fill-{i}"),
            })
            .unwrap();
    }
    let current = Current::default();
    let observe = async |extra: usize, candidates: &Candidates| {
        fixture.fake.enqueue(Response::Rows(rows(extra)));
        fixture.adapter.refresh().await;
        fixture
            .adapter
            .overview_with_bindings(&current, Some((&index, candidates)))
    };
    let kinds = |overview: &[serde_json::Value], kind: &str| -> Vec<serde_json::Value> {
        overview
            .iter()
            .filter(|item| item["kind"] == kind)
            .cloned()
            .collect()
    };
    let fits = |overview: &[serde_json::Value]| {
        kinds(overview, "terminal").len() == count
            && kinds(overview, "terminal_binding").len() == 1
            && kinds(overview, "terminals_partial").is_empty()
    };

    // Control: with room left, every pane without a confirmed binding gets
    // a code.
    let roomy = observe(0, &Candidates::default()).await;
    assert!(fits(&roomy));
    assert!(
        kinds(&roomy, "terminal")
            .iter()
            .all(|row| row["candidate_code"].is_string())
    );

    // The largest title at which every row and confirmed value still fits.
    let (mut low, mut high) = (0, COCKPIT_OVERVIEW_PAGE_BYTES);
    assert!(fits(&observe(low, &exhausted).await));
    assert!(!fits(&observe(high, &exhausted).await));
    while high - low > 1 {
        let middle = (low + high) / 2;
        if fits(&observe(middle, &exhausted).await) {
            low = middle;
        } else {
            high = middle;
        }
    }

    let overview = observe(low, &Candidates::default()).await;
    assert!(fits(&overview));
    for row in kinds(&overview, "terminal")
        .iter()
        .chain(&kinds(&overview, "terminal_binding"))
    {
        assert_eq!(
            row["binding"]["old"]["issue"],
            u64::MAX.to_string(),
            "{row}"
        );
    }
    let bytes: usize = overview.iter().map(|item| item.to_string().len() + 1).sum();
    assert!(bytes <= COCKPIT_OVERVIEW_PAGE_BYTES / 2);
}

// M5 mutations: tail a pane that is in a mode, read the mode flag from
// another PANEFMT field, accept only "1" as a mode (a count of 2 then fails
// the whole listing or is tailed), infer from a capture whose own mode line
// is non-zero, or let a non-number mode fail the other panes.
#[tokio::test]
async fn t_infer_skips_a_pane_in_a_mode() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let prompt = "Would you like to run the following command?";
    let state = |fixture: &Fixture, row: &str| {
        let token = fixture.pane(row).identity;
        fixture
            .adapter
            .overview()
            .into_iter()
            .find(|item| {
                item["kind"] == "terminal" && item["target_token"] == serde_json::json!(token)
            })
            .map(|pane| pane["state"].clone())
            .unwrap()
    };
    // tmux counts modes: 2 is a pane in two modes. The other pane is listed.
    let two_modes = ROW.replacen("\t10\t0\t", "\t10\t2\t", 1);
    let before = fixture.fake.count();
    // A tail reply is queued, so a tail of the moded pane would infer the wait.
    fixture.observe_rows(&[&two_modes, ROW_B], &[prompt]).await;
    assert_eq!(fixture.fake.count(), before + 1);
    assert!(state(&fixture, &two_modes)["rule_id"].is_null());
    fixture.pane(ROW_B);
    fixture.fake.trial.lock().unwrap().clear();

    // The pane enters a mode between the listing and the capture: the
    // capture reads the mode with the screen and is discarded.
    fixture.fake.enqueue(Response::Rows(vec![ROW.into()]));
    fixture
        .fake
        .enqueue(Response::Proven(format!("1\n{prompt}\n")));
    fixture.adapter.refresh().await;
    assert!(state(&fixture, ROW)["rule_id"].is_null());

    // A mode that is not a number affects only its own pane.
    let odd = ROW.replacen("\t10\t0\t", "\t10\tx\t", 1);
    fixture
        .fake
        .enqueue(Response::Rows(vec![odd.clone(), ROW_B.into()]));
    fixture
        .fake
        .enqueue(Response::Proven(format!("x\n{prompt}\n")));
    fixture.adapter.refresh().await;
    assert_eq!(
        state(&fixture, &odd),
        serde_json::json!({"is": "unknown", "reason": "tail_unavailable"})
    );
    fixture.pane(ROW_B);

    // Out of every mode, the same screen infers the wait.
    fixture.observe_rows(&[ROW], &[prompt]).await;
    assert_eq!(
        state(&fixture, ROW)["rule_id"],
        "codex_command_confirmation"
    );
}

// M7 mutations: attach a worktree's candidate list to each terminal, size the
// association from the space left after earlier rows, drop `ambiguous`, the
// count or the worktree identity when the candidates do not fit, skip the
// Task ID list, or key the worktree row by its path.
#[tokio::test]
async fn overview_keeps_every_row_and_the_ambiguity_of_a_large_worktree() {
    use crate::{
        cockpit::assoc::{Current, Observation, Task},
        domain::{GoalId, ProjectId, TaskId},
        runtime::control::{CockpitLocationSource, Shown},
    };
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    fixture
        .observe_rows(&[ROW, ROW_B], &["ordinary output"])
        .await;
    let root = std::path::Path::new("/synthetic/large/worktree");
    let project = ProjectId::new();
    let tasks = |count: usize| -> Vec<_> {
        (0..count)
            .map(|_| Task {
                project,
                goal: GoalId::new(),
                id: TaskId::new(),
                issue: Some(7),
                path: root.to_path_buf(),
                phase: Shown::Absent {},
                branch: Shown::Value {
                    value: "b".repeat(64),
                },
                location_source: CockpitLocationSource::TaskRecord,
            })
            .collect()
    };
    let current = Current {
        epoch: Some(0),
        reason: "projection_changed",
    };
    // 2048 candidates do not fit as fields and are listed by Task ID; 8192
    // do not fit as IDs either and keep their count.
    for (count, ids) in [(2048, true), (8192, false)] {
        let tasks = tasks(count);
        for row in [ROW, ROW_B] {
            fixture.adapter.set_association(
                fixture.pane(row).identity,
                Observation::fixture(root, tasks.clone(), 0),
            );
        }
        let overview = fixture.adapter.overview_at(&current);
        let terminals: Vec<_> = overview
            .iter()
            .filter(|item| item["kind"] == "terminal")
            .collect();
        assert_eq!(terminals.len(), 2);
        assert!(
            overview
                .iter()
                .all(|item| item["kind"] != "terminals_partial")
        );
        let worktrees: Vec<_> = overview
            .iter()
            .filter(|item| item["kind"] == "worktree")
            .collect();
        let [worktree] = worktrees.as_slice() else {
            panic!("one worktree row: {worktrees:?}");
        };
        let id = &worktree["worktree_id"];
        assert!(id.is_string());
        for terminal in terminals {
            assert_eq!(&terminal["association"]["worktree_id"], id);
            let tasks = &terminal["association"]["worktree_task"];
            assert_eq!(tasks["is"], "ambiguous", "{tasks}");
            assert_eq!(tasks["count"], count);
            assert!(tasks.get("candidates").is_none());
        }
        if ids {
            assert_eq!(
                worktree["tasks"],
                serde_json::json!({"is": "ambiguous", "count": count, "reason": "listed_by_task_id"})
            );
            let listed: Vec<_> = worktree["task_ids"].as_array().unwrap().clone();
            let expected: Vec<_> = tasks
                .iter()
                .map(|task| serde_json::json!(task.id))
                .collect();
            assert_eq!(listed, expected);
        } else {
            assert_eq!(
                worktree["tasks"],
                serde_json::json!({"is": "ambiguous", "count": count, "reason": "overview_byte_limit"})
            );
            assert!(worktree.get("task_ids").is_none());
        }
        let bytes: usize = overview.iter().map(|item| item.to_string().len() + 1).sum();
        assert!(bytes <= COCKPIT_OVERVIEW_PAGE_BYTES / 2);
    }
}

// Rule 5 / Sol r2 M6 mutation: keep the previous associations when a poll
// cannot finish (the pane then shows an older Project and worktree).
#[tokio::test]
async fn overview_shows_the_reason_of_an_unfinished_association_poll() {
    use crate::cockpit::assoc::{Current, Observation};
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    fixture.observe(ROW, Some("ordinary output")).await;
    let token = fixture.pane(ROW).identity;
    let root = std::path::Path::new("/synthetic/kept/worktree");
    fixture
        .adapter
        .set_association(token, Observation::fixture(root, Vec::new(), 0));
    let current = Current {
        epoch: Some(0),
        reason: "projection_changed",
    };
    let association = |fixture: &Fixture| {
        fixture
            .adapter
            .overview_at(&current)
            .into_iter()
            .find(|item| item["kind"] == "terminal")
            .map(|pane| pane["association"].clone())
            .unwrap()
    };
    assert_eq!(
        association(&fixture)["worktree"]["value"],
        "/synthetic/kept/worktree"
    );
    let cwds = std::collections::HashMap::from([(token, "/tmp".to_owned())]);
    fixture
        .adapter
        .record_associations(&cwds, Err("association_timeout"));
    let shown = association(&fixture);
    let reason = serde_json::json!({"is": "unknown", "reason": "association_timeout"});
    assert_eq!(shown["project"], reason);
    assert_eq!(shown["worktree"], reason);
    assert!(shown.get("worktree_id").is_none());
}

// T-SANITIZE mutation: return the raw proven payload from the capture adapter.
#[tokio::test]
async fn t_sanitize_proven_snapshot_before_returning_to_the_view() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    fixture.fake.enqueue(Response::Proven(
        "80\t24\t2\t3\t1\t0\n\x1b]52;c;secret\x07\x1b[32mgreen\x1b[m\n".into(),
    ));
    let screen = fixture.adapter.capture(pane).await.unwrap().screen;
    assert_eq!(
        (screen.width, screen.height, screen.cursor),
        (80, 24, Some([2, 3]))
    );
    assert!(screen.alternate_on);
    assert!(!screen.mode_on);
    assert_eq!(screen.cells, "\x1b[32mgreen\x1b[m\n");
}
