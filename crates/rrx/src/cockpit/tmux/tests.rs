use super::{
    Adapter, Directory, ProvenVersion, identity, limits_digest,
    spawn::{Client, Executable, Failure, FutureOf, Output, Request, Spawner},
    template::{Invocation, Template},
};
use crate::cockpit::{
    limits::TMUX_PROVEN_VERSIONS,
    server::{Outcome, Pane, Refusal, State},
};
use std::{
    collections::VecDeque,
    fs, io,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::oneshot;

const CLIENT: &str = "tmux 3.8";
const SERVER: &str = "3.8";
const ROW: &str = "$1\t@2\t%3\t40\t0\t\t\t10\tsession\twindow\ttitle\tcodex\t/tmp";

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
    Refused,
    Lost,
}

struct Trial {
    response: Response,
    gate: Option<oneshot::Receiver<()>>,
}

#[derive(Default)]
struct Fake {
    spawns: AtomicUsize,
    stopped: Arc<AtomicUsize>,
    trial: Mutex<VecDeque<Trial>>,
    entered: tokio::sync::Notify,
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
}

pub(super) fn markers(invocation: &Invocation) -> (&str, &str, &str) {
    let args = invocation.argv();
    let mut true_lines = args[args.len() - 2].split('"').skip(1).step_by(2);
    let begin = true_lines.next().unwrap();
    let end = true_lines.last().unwrap();
    let refused = args.last().unwrap().split('"').nth(1).unwrap();
    (begin, end, refused)
}

impl Spawner for Fake {
    fn executable(&self) -> io::Result<Option<Executable>> {
        Ok(None)
    }

    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>> {
        let (reply, gate) = match request {
            Request::Version => (ok(format!("{CLIENT}\n")), None),
            Request::Command(invocation) => {
                self.spawns.fetch_add(1, Ordering::SeqCst);
                let Trial { response, gate } = self
                    .trial
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected tmux command");
                let reply = match response {
                    Response::Generation { socket, version } => {
                        assert_eq!(invocation.argv()[3], "display-message");
                        let path = socket.map_or(invocation.argv()[2].as_str(), |path| path);
                        ok(format!("{path}\t100\t200\t{version}\n"))
                    }
                    Response::Proven(body) => {
                        let (begin, end, _) = markers(invocation);
                        ok(format!("{begin}\n{body}{end}\n"))
                    }
                    Response::Refused => {
                        let (_, _, refused) = markers(invocation);
                        ok(format!("{refused}\n"))
                    }
                    Response::Lost => Err(Failure::Unavailable),
                };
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

struct Fixture {
    adapter: Arc<Adapter>,
    fake: Arc<Fake>,
    directory: Directory,
    listener: UnixListener,
    temp: tempfile::TempDir,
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

    async fn observe(&self, row: &str, tail: Option<&str>) -> Pane {
        self.fake.enqueue(Response::Proven(format!("{row}\n")));
        if let Some(tail) = tail {
            self.fake.enqueue(Response::Proven(format!("{tail}\n")));
        }
        self.adapter.refresh().await;
        let admission = self.adapter.registry.live().pop().unwrap();
        let row = identity::Row::parse(&admission.generation, row.as_bytes()).unwrap();
        let token = identity::token(&self.adapter.key, &row.identity);
        self.adapter.resolve_pane(token).unwrap()
    }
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

// T-ADMIT mutations: keep an admission after a proved refusal or load it
// into a restarted adapter.
#[tokio::test]
async fn t_admit_guard_refusal_expires_generation() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let pane = fixture.observe(ROW, Some("ordinary output")).await;
    fixture.fake.enqueue(Response::Refused);
    let mut running = fixture.adapter.prepare_input(pane, b"x").unwrap()().unwrap();
    assert_eq!(running.wait().await, Outcome::Refused(Refusal::TargetStale));
    assert_eq!(
        fixture.adapter.prepare_input(pane, b"x").err(),
        Some(Refusal::TargetStale)
    );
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
    assert_eq!(fixture.fake.count(), count);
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
        let evidence = format!(
            "| `{}` | `{}` | `{}` | `{}` |",
            entry.client, entry.server, entry.restricted_input, entry.limits_digest
        );
        assert!(index.lines().any(|line| line.starts_with(&evidence)));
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
    assert!(futures_util::poll!(&mut capture).is_pending());
    assert_eq!(fixture.fake.count(), previous + 1);
    let replacement = ROW.replacen("%3\t40", "%3\t41", 1);
    fixture.observe(&replacement, Some("ordinary output")).await;
    release.send(()).unwrap();
    assert_eq!(capture.await.err(), Some(Refusal::TargetStale));
}

// T-INFER mutation: keep a prior match after the next successful observation
// finds no rule or use terminal text older than the last non-empty lines.
#[tokio::test]
async fn t_infer_replaces_the_previous_visible_match() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let prompt = "Would you like to run the following command?";
    fixture.observe(ROW, Some(prompt)).await;
    let overview = fixture.adapter.overview();
    let pane = overview
        .iter()
        .find(|item| item["kind"] == "terminal")
        .unwrap();
    assert_eq!(pane["state"]["is"], "inferred");
    assert_eq!(pane["state"]["rule_id"], "codex_command_confirmation");
    assert!(pane["state"]["observed_at_ms"].is_number());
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

// L4 mutation: accept extra columns or skip the fixed grammar before use.
#[tokio::test]
async fn panefmt_drops_malformed_lines_and_keeps_neighbours() {
    let fixture = Fixture::normal(false);
    fixture.admit().await;
    let admission = fixture.adapter.registry.live().pop().unwrap();
    let tab = ROW.replacen("title", "tab\tinside", 1);
    let newline = ROW.replacen("title", "new\nline", 1);
    let bad_id = ROW.replacen("%3", "%3'", 1);
    let bad_flag = ROW.replacen("\t0\t", "\t2\t", 1);
    for bad in [tab, newline, bad_id, bad_flag] {
        fixture
            .fake
            .enqueue(Response::Proven(format!("{bad}\n{ROW}\n")));
        let rows = fixture.adapter.read_panes(&admission).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "title");
    }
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
