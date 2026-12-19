use super::*;
use serde_json::json;
use std::{collections::VecDeque, ffi::OsString, io::Read, sync::atomic::Ordering};
use tokio::{sync::oneshot, time};

const VERSION: &str = "fixture-version";
const SESSION: Uuid = Uuid::nil();
pub(in crate::cockpit) const LISTED: &[u8] = br#"{"status":"ok","terminals":[
  {"id":"fixture-terminal","title":"Fixture","cwd":"/fixture/first"},
  {"id":"unsafe;id","title":"Invalid row"}
]}"#;
pub(in crate::cockpit) const FOCUSED: &[u8] = br#"{"status":"ok"}"#;

/// A one-time stop inside a fake: the fake reports `reached` and blocks
/// until the test sends `resume`. It runs on the caller's blocking thread.
pub(in crate::cockpit) struct Pause {
    pub(in crate::cockpit) reached: oneshot::Receiver<()>,
    pub(in crate::cockpit) resume: oneshot::Sender<()>,
}

type PauseSlot = Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>;

fn arm(slot: &PauseSlot) -> Pause {
    let (reached_tx, reached) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    *slot.lock().unwrap() = Some((reached_tx, resume_rx));
    Pause { reached, resume }
}

fn stop_at(slot: &PauseSlot) {
    let pause = slot.lock().unwrap().take();
    if let Some((reached, resume)) = pause {
        let _ = reached.send(());
        let _ = resume.blocking_recv();
    }
}

fn generation() -> Generation {
    Generation {
        pid: 42,
        start_time: (10, 20),
        executable_path: "/fixture/one.app/Contents/MacOS/ghostty".into(),
        version: VERSION.into(),
    }
}

type Observations = Vec<Result<Generation, ()>>;

struct FakeProcesses {
    present: Mutex<Observations>,
    next_scans: Mutex<VecDeque<Observations>>,
    consent: AtomicBool,
    consent_pause: PauseSlot,
    /// The answer for a stored generation's PID. `None`: present exactly
    /// when the current scan lists that generation.
    stored: Mutex<Option<Result<bool, Refusal>>>,
}

impl ProcessSource for FakeProcesses {
    fn generation_present(&self, generation: &GhosttyGeneration) -> Result<bool, Refusal> {
        if let Some(answer) = *self.stored.lock().unwrap() {
            return answer;
        }
        Ok(self.present.lock().unwrap().iter().any(|seen| {
            seen.as_ref()
                .is_ok_and(|seen| seen.binding_generation() == *generation)
        }))
    }

    fn scan(&self) -> Result<Candidates, Refusal> {
        let observations = self
            .next_scans
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| self.present.lock().unwrap().clone());
        Ok(observations.into_iter().collect())
    }

    fn check_consent(&self, _: u32) -> Result<(), Refusal> {
        stop_at(&self.consent_pause);
        if self.consent.load(Ordering::Relaxed) {
            Ok(())
        } else {
            Err(Refusal::ConsentRequired)
        }
    }
}

struct Call {
    program: OsString,
    args: Vec<OsString>,
    body: Vec<u8>,
}

struct FakeScripts {
    calls: Mutex<Vec<Call>>,
    replies: Mutex<VecDeque<&'static [u8]>>,
    pause: PauseSlot,
}

impl ScriptRunner for FakeScripts {
    fn run(&self, invocation: Invocation) -> Result<Vec<u8>, Refusal> {
        let command = invocation.command().unwrap();
        let mut body = Vec::new();
        invocation.stdin().unwrap().read_to_end(&mut body).unwrap();
        self.calls.lock().unwrap().push(Call {
            program: command.get_program().into(),
            args: command.get_args().map(OsString::from).collect(),
            body,
        });
        stop_at(&self.pause);
        Ok(self.replies.lock().unwrap().pop_front().unwrap().to_vec())
    }
}

/// An adapter over fake processes and scripts. The server tests use it
/// through `State::with_terminals`, the constructor `serve` uses.
pub(in crate::cockpit) struct Fixture {
    adapter: Arc<Adapter<'static>>,
    processes: Arc<FakeProcesses>,
    scripts: Arc<FakeScripts>,
}

impl Fixture {
    fn new(pins: &'static [&'static str], replies: &[&'static [u8]]) -> Self {
        let processes = Arc::new(FakeProcesses {
            present: Mutex::new(vec![Ok(generation())]),
            next_scans: Mutex::default(),
            consent: AtomicBool::new(true),
            consent_pause: Mutex::default(),
            stored: Mutex::default(),
        });
        let scripts = Arc::new(FakeScripts {
            calls: Mutex::default(),
            replies: Mutex::new(replies.iter().copied().collect()),
            pause: Mutex::default(),
        });
        Self {
            adapter: Arc::new(Adapter::new(processes.clone(), scripts.clone(), pins)),
            processes,
            scripts,
        }
    }

    /// One proven instance (pid 42) whose script runs return `replies` in order.
    pub(in crate::cockpit) fn proven(replies: &[&'static [u8]]) -> Self {
        Self::new(&[VERSION], replies)
    }

    pub(in crate::cockpit) fn adapter(&self) -> Arc<Adapter<'static>> {
        self.adapter.clone()
    }

    /// Put `count` unreadable candidates before the proven instance.
    pub(in crate::cockpit) fn unreadable(&self, count: usize) {
        let mut present = vec![Err(()); count];
        present.push(Ok(generation()));
        *self.processes.present.lock().unwrap() = present;
    }

    /// A target of the proven instance's generation.
    pub(in crate::cockpit) fn binding_target(&self, id: &str) -> TerminalBindingTarget {
        generation().binding_target(id)
    }

    /// Report Automation consent as not granted to every later check.
    pub(in crate::cockpit) fn deny_consent(&self) {
        self.processes.consent.store(false, Ordering::Relaxed);
    }

    /// Answer every later check of a stored generation's process with `answer`.
    pub(in crate::cockpit) fn stored_process(&self, answer: Result<bool, Refusal>) {
        *self.processes.stored.lock().unwrap() = Some(answer);
    }

    /// Make every later scan list `observations`.
    pub(in crate::cockpit) fn scans(&self, observations: Vec<Result<Generation, ()>>) {
        *self.processes.present.lock().unwrap() = observations;
    }

    /// Stop the next script run after it was recorded as started.
    pub(in crate::cockpit) fn pause_script(&self) -> Pause {
        arm(&self.scripts.pause)
    }

    /// Stop the next permission preflight, before any Focus child starts.
    pub(in crate::cockpit) fn pause_consent(&self) -> Pause {
        arm(&self.processes.consent_pause)
    }

    /// The arguments after `-l JavaScript -` of every started script.
    pub(in crate::cockpit) fn script_args(&self) -> Vec<Vec<OsString>> {
        let calls = self.scripts.calls.lock().unwrap();
        calls.iter().map(|call| call.args[3..].to_vec()).collect()
    }

    fn focus(&self, token: TargetToken) -> Result<(), Refusal> {
        self.adapter.focus(SESSION, token, &|| true)
    }

    /// One Discover, which consumes one script reply; the first row's token.
    pub(in crate::cockpit) fn discover_token(&self) -> TargetToken {
        self.adapter.discover(SESSION).unwrap().terminals[0].target_token
    }

    pub(in crate::cockpit) fn calls(&self) -> usize {
        self.scripts.calls.lock().unwrap().len()
    }
}

// L3 mutations: use the saved pid/terminal ID as script arguments, skip the
// Discover requirement, or accept the list across a generation change.
#[test]
fn binding_observes_ghostty_through_a_fresh_checked_list() {
    let fixture = Fixture::proven(&[LISTED, LISTED, LISTED]);
    let target = generation().binding_target("fixture-terminal");
    assert_eq!(
        fixture.adapter.binding_observation(&target),
        Err(Refusal::TargetStale)
    );
    let mut old = generation();
    old.pid += 1;
    assert_eq!(
        fixture
            .adapter
            .binding_observation(&old.binding_target("fixture-terminal")),
        Ok(None)
    );
    assert_eq!(fixture.calls(), 0);

    fixture.discover_token();
    assert_eq!(
        fixture.adapter.binding_observation(&target),
        Ok(Some((target.clone(), Some("/fixture/first".into())))),
    );
    fixture.processes.next_scans.lock().unwrap().extend([
        vec![Ok(generation())],
        vec![Ok(generation())],
        vec![Ok(old)],
    ]);
    assert_eq!(
        fixture.adapter.binding_observation(&target),
        Err(Refusal::TargetStale)
    );
    assert_eq!(fixture.script_args(), vec![vec![OsString::from("42")]; 3]);
}

// Rule 2 mutations: report gone when the scan does not show the stored
// generation (none running, or another one) while its process is still
// that generation or cannot be checked; or report anything but gone once
// the process check proves it ended.
#[test]
fn binding_gone_needs_the_stored_process_to_end() {
    let fixture = Fixture::proven(&[]);
    let mut stored = generation();
    stored.start_time.1 += 1;
    let target = stored.binding_target("fixture-terminal");
    for scan in [vec![Ok(generation())], vec![]] {
        fixture.scans(scan);
        for answer in [Ok(true), Err(Refusal::UnreadableCandidate)] {
            fixture.stored_process(answer);
            assert_eq!(
                fixture.adapter.binding_observation(&target),
                Err(Refusal::UnreadableCandidate)
            );
        }
        fixture.stored_process(Ok(false));
        assert_eq!(fixture.adapter.binding_observation(&target), Ok(None));
    }
    assert_eq!(fixture.calls(), 0);
}

// T-GHOSTTY-CLOSED mutations: publish the invalid id, dispatch an unknown
// token, or use a request/display string in the focus argv.
#[test]
fn t_ghostty_closed_adapter() {
    let fixture = Fixture::new(&[VERSION], &[LISTED, FOCUSED]);
    let discovery = fixture.adapter.discover(SESSION).unwrap();
    assert_eq!(discovery.terminals.len(), 1);
    let token = discovery.terminals[0].target_token;
    let public = serde_json::to_value(discovery).unwrap();
    assert_eq!(
        public,
        json!({"terminals": [{
            "target_token": token, "title": "Fixture", "working_directory": "/fixture/first"
        }]})
    );
    let mut unknown = token;
    unknown.0[0] ^= 1;
    assert_eq!(fixture.focus(unknown), Err(Refusal::TargetStale));
    assert_eq!(fixture.calls(), 1);
    assert_eq!(fixture.focus(token), Ok(()));
    let calls = fixture.scripts.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(&calls[0].args[3..], &["42"].map(OsString::from));
    assert_eq!(
        &calls[1].args[3..],
        &["42", "fixture-terminal"].map(OsString::from)
    );
}

// T-GHOSTTY-GEN mutations: drop generation from the stored identity, omit
// the pre-run or post-run read, or retain a token over a same-PID relaunch.
#[test]
fn t_ghostty_gen_adapter() {
    let fixture = Fixture::new(&[VERSION], &[LISTED, FOCUSED, LISTED]);
    let old = generation();
    let mut restarted = old.clone();
    restarted.start_time.1 += 1;
    let token = fixture.discover_token();

    *fixture.processes.present.lock().unwrap() = vec![Ok(restarted.clone())];
    assert_eq!(fixture.focus(token), Err(Refusal::TargetStale));
    assert_eq!(fixture.calls(), 1);

    // The generation changes after selecting the target but before dispatch.
    *fixture.processes.next_scans.lock().unwrap() =
        [vec![Ok(old.clone())], vec![Ok(restarted.clone())]].into();
    assert_eq!(fixture.focus(token), Err(Refusal::TargetStale));
    assert_eq!(fixture.calls(), 1);

    // The runner reports success before the post-run read sees the relaunch.
    *fixture.processes.next_scans.lock().unwrap() = [vec![Ok(old.clone())], vec![Ok(old)]].into();
    assert_eq!(fixture.focus(token), Err(Refusal::TargetStale));
    assert_eq!(fixture.calls(), 2);
    assert_ne!(fixture.discover_token(), token);
    assert_eq!(fixture.focus(token), Err(Refusal::TargetStale));
    assert_eq!(fixture.calls(), 3);
}

// T-GHOSTTY-GEN mutation: publish a List result after its generation changes.
#[test]
fn t_ghostty_gen_adapter_discards_unstable_list() {
    let fixture = Fixture::new(&[VERSION], &[LISTED]);
    let mut restarted = generation();
    restarted.start_time.1 += 1;
    *fixture.processes.next_scans.lock().unwrap() = [
        vec![Ok(generation())],
        vec![Ok(generation())],
        vec![Ok(restarted)],
    ]
    .into();
    assert_eq!(
        fixture.adapter.discover(SESSION).unwrap_err().error,
        Refusal::TargetStale
    );
    assert!(fixture.adapter.inventory.lock().unwrap().listing.is_none());
    assert_eq!(fixture.calls(), 1);
}

// T-GHOSTTY-GEN mutations: admit an unproven version or choose the first
// of multiple proven generations.
#[test]
fn t_ghostty_gen_adapter_refuses_unproven_and_ambiguous() {
    let unproven = Fixture::new(&[], &[]);
    assert_eq!(
        unproven.adapter.discover(SESSION).unwrap_err().error,
        Refusal::UnsupportedVersion
    );
    assert_eq!(
        unproven.focus(TargetToken([0; 32])),
        Err(Refusal::UnsupportedVersion)
    );
    assert_eq!(unproven.calls(), 0);

    let ambiguous = Fixture::new(&[VERSION], &[]);
    let mut second = generation();
    second.pid += 1;
    *ambiguous.processes.present.lock().unwrap() = vec![Ok(generation()), Ok(second)];
    assert_eq!(
        ambiguous.adapter.discover(SESSION).unwrap_err().error,
        Refusal::AmbiguousInstances
    );
    assert_eq!(
        ambiguous.focus(TargetToken([0; 32])),
        Err(Refusal::AmbiguousInstances)
    );
    assert_eq!(ambiguous.calls(), 0);
}

// Consent mutations: treat an unknown token as a request to run JXA, skip
// the fresh permission check after a successful Discover (for Focus or a
// binding List), or gate Discover on pre-existing consent.
#[test]
fn t_ghostty_consent_only_discover_may_run_without_consent() {
    let fixture = Fixture::new(&[VERSION], &[br#"{"status":"consent_required"}"#, LISTED]);
    fixture.processes.consent.store(false, Ordering::Relaxed);
    let unknown = TargetToken([0; 32]);
    assert_eq!(fixture.focus(unknown), Err(Refusal::ConsentRequired));
    assert_eq!(fixture.calls(), 0);
    assert_eq!(
        fixture.adapter.discover(SESSION).unwrap_err().error,
        Refusal::ConsentRequired
    );
    assert_eq!(fixture.focus(unknown), Err(Refusal::ConsentRequired));
    assert_eq!(fixture.calls(), 1);

    fixture.processes.consent.store(true, Ordering::Relaxed);
    let token = fixture.discover_token();
    fixture.processes.consent.store(false, Ordering::Relaxed);
    assert_eq!(fixture.focus(token), Err(Refusal::ConsentRequired));
    assert_eq!(
        fixture
            .adapter
            .binding_observation(&generation().binding_target("fixture-terminal")),
        Err(Refusal::ConsentRequired)
    );
    assert_eq!(fixture.calls(), 2);
}

// L3 mutations: use a script pathname or inline script argument instead
// of '-', or change what the embedded-script pipe delivers.
#[test]
fn t_ghostty_l3_embedded_scripts_on_stdin() {
    let fixture = Fixture::new(&[VERSION], &[LISTED, FOCUSED]);
    let token = fixture.discover_token();
    fixture.focus(token).unwrap();
    let calls = fixture.scripts.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (call, body) in calls.iter().zip([
        include_bytes!("../list.js").as_slice(),
        include_bytes!("../focus.js").as_slice(),
    ]) {
        assert_eq!(call.program, "/usr/bin/osascript");
        assert_eq!(
            &call.args[..3],
            &["-l", "JavaScript", "-"].map(OsString::from)
        );
        assert_eq!(call.body, body);
    }
}

// L8 mutations: abort the scan on the first unreadable candidate, discard
// its typed reason, or turn an unreadable-only scan into not_running.
#[test]
fn t_ghostty_l8_skips_unreadable_candidates() {
    let fixture = Fixture::new(&[VERSION], &[LISTED]);
    *fixture.processes.present.lock().unwrap() = vec![Err(()), Ok(generation())];
    let listed = serde_json::to_value(fixture.adapter.discover(SESSION).unwrap()).unwrap();
    assert_eq!(listed["terminals"].as_array().unwrap().len(), 1);
    let skipped = json!({"reason":"unreadable_candidate","count":1});
    assert_eq!(listed["skipped"], skipped);
    assert_eq!(fixture.calls(), 1);

    *fixture.processes.present.lock().unwrap() = vec![Err(())];
    let error = fixture.adapter.discover(SESSION).unwrap_err();
    assert_eq!(error.error, Refusal::UnreadableCandidate);
    assert_eq!(serde_json::to_value(error).unwrap()["skipped"], skipped);
    *fixture.processes.present.lock().unwrap() = vec![];
    assert_eq!(
        fixture.adapter.discover(SESSION).unwrap_err().error,
        Refusal::NotRunning
    );
    assert_eq!(fixture.calls(), 1);
}

// Opus L5 mutations: wait indefinitely, keep the inventory locked while
// waiting, or allow a second native query while the first is still blocked.
#[tokio::test]
async fn t_ghostty_stalled_consent_leaves_discover_available() {
    let mut fixture = Fixture::proven(&[LISTED, LISTED, FOCUSED]);
    Arc::get_mut(&mut fixture.adapter).unwrap().consent_timeout = Duration::from_secs(1);
    let token = fixture.discover_token();
    let Pause { reached, resume } = fixture.pause_consent();
    let adapter = fixture.adapter();
    let focus = tokio::task::spawn_blocking(move || adapter.focus(SESSION, token, &|| true));
    let guard_timeout = Duration::from_secs(5);
    time::timeout(guard_timeout, reached)
        .await
        .unwrap()
        .unwrap();

    // The fake has no result until released below, after both checks.
    assert_eq!(fixture.discover_token(), token);
    assert_eq!(
        time::timeout(guard_timeout, focus).await.unwrap().unwrap(),
        Err(Refusal::Unavailable)
    );
    assert_eq!(fixture.focus(token), Err(Refusal::Unavailable));
    assert_eq!(fixture.calls(), 2);
    resume.send(()).unwrap();
}

// Opus L7 mutations: ignore skips on Discover, update the Focus guard
// only after a successful List, or skip the recheck after consent.
#[tokio::test]
async fn t_ghostty_focus_requires_a_complete_discover() {
    let fixture = Fixture::proven(&[LISTED, LISTED, FOCUSED, FOCUSED]);
    fixture.unreadable(1);
    let token = fixture.discover_token();

    fixture.unreadable(0);
    assert_eq!(fixture.focus(token), Err(Refusal::UnreadableCandidate));
    assert_eq!(fixture.calls(), 1);
    assert_eq!(fixture.discover_token(), token);
    assert_eq!(fixture.focus(token), Ok(()));

    let Pause { reached, resume } = fixture.pause_consent();
    let adapter = fixture.adapter();
    let focus = tokio::task::spawn_blocking(move || adapter.focus(SESSION, token, &|| true));
    let guard_timeout = Duration::from_secs(5);
    time::timeout(guard_timeout, reached)
        .await
        .unwrap()
        .unwrap();
    *fixture.processes.present.lock().unwrap() = vec![Err(())];
    assert_eq!(
        fixture.adapter.discover(SESSION).unwrap_err().error,
        Refusal::UnreadableCandidate
    );
    fixture.unreadable(0);
    resume.send(()).unwrap();
    assert_eq!(
        time::timeout(guard_timeout, focus).await.unwrap().unwrap(),
        Err(Refusal::UnreadableCandidate)
    );
    assert_eq!(fixture.focus(token), Err(Refusal::UnreadableCandidate));
    assert_eq!(fixture.calls(), 3);
}
