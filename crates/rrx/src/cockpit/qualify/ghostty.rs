use super::*;
use crate::{
    cockpit::{
        assoc::{Project, Projection},
        binding::{Candidates as BindingCandidates, Display, DisplayIndex},
        ghostty::{
            Adapter,
            process::{DiscoveryError, Generation, candidates, select},
            scripts::{OSASCRIPT, Script, checked_call},
        },
        limits::{COCKPIT_LIST_BYTES, GHOSTTY_SCRIPT_TIMEOUT},
        projection::OverviewClient,
        server::{Refusal, TargetToken},
    },
    domain::ProjectId,
    runtime::control::CockpitRepositoryIdentity,
};
use rrx_process_tracker::macos_metadata::{executable, live_identity, process_ids};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin},
    sync::mpsc::{self, Receiver},
};
use uuid::Uuid;

const OBSERVER_TIMEOUT: Duration = Duration::from_secs(10);
const FOCUS_RUNS: usize = 1_000;
const EXITED_RUNS: usize = 1_000;
const PID_ATTEMPTS: usize = 130_000;
/// macOS hands out PIDs in order up to 99,998, so reaching a just-freed PID
/// takes about one full wrap; at about 5 ms per owned spawn that is about 500 s.
const PID_CYCLE_TIME: Duration = Duration::from_secs(900);
const TITLE_A: &str = "rrx-118-a";
const TITLE_B: &str = "rrx-118-b";

struct Harness {
    dir: PathBuf,
    evidence: PathBuf,
    version: String,
    observer: Observer,
    screenshots: usize,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptReply {
    status: String,
    #[serde(default)]
    terminals: Vec<Terminal>,
    frontmost_id: Option<String>,
}

#[derive(Clone, serde::Deserialize)]
struct Terminal {
    id: String,
    title: String,
    cwd: String,
}

struct Observer {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Value>,
    reader: Option<thread::JoinHandle<()>>,
    // The last close mark sent; each interval gets a fresh one, so a late
    // reply for an earlier interval cannot close this one.
    marks: u64,
}

struct OwnedFixture(Child);

impl Drop for OwnedFixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Observer {
    fn start(dir: &Path) -> Result<Self> {
        let mut compiler = command(Path::new("/usr/bin/swiftc"), dir);
        let source = dir.join("observer.swift");
        fs::write(&source, include_bytes!("ghostty-observer.swift"))?;
        let binary = dir.join("ghostty-observer");
        compiler
            .args(["-swift-version", "5", "-module-cache-path"])
            .arg(dir.join("swift-cache"))
            .arg("-o")
            .arg(&binary)
            .arg(&source);
        let compile = run(compiler, dir, 64 * 1024, Duration::from_secs(120))?;
        if !compile.success() {
            anyhow::bail!(
                "observer compile failed: {}",
                String::from_utf8_lossy(&compile.stderr)
                    .replace(&dir.to_string_lossy().to_string(), "<fixture>")
            );
        }
        // The source is in the harness hash; record the binary that ran too.
        emit(json!({"group": "ghostty", "observer_binary_sha256": digest(&binary)?}));
        let mut cmd = command(&binary, dir);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = rrx_spawn_hygiene::spawn_std(cmd)?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let (send, replies) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(value) = serde_json::from_str(&line) else {
                    break;
                };
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        let observer = Self {
            child,
            stdin,
            replies,
            reader: Some(reader),
            marks: 0,
        };
        let started = observer.replies.recv_timeout(OBSERVER_TIMEOUT)?;
        ensure!(started["started"] == true, "observer did not start");
        // P-G6 cannot be observed without Accessibility; stop before the
        // operator spends the consent steps on a run that cannot finish.
        ensure!(
            started["trusted"] == true,
            "observer is not Accessibility-trusted: macOS was asked to add the terminal app \
             that runs this harness to System Settings → Privacy & Security → Accessibility; \
             turn it on there, quit it with Cmd+Q, reopen it and run again"
        );
        Ok(observer)
    }

    fn request(&mut self, request: &str) -> Result<Value> {
        writeln!(self.stdin, "{request}")?;
        Ok(self.replies.recv_timeout(OBSERVER_TIMEOUT)?)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// How one operator line is read. Only the exact expected word advances;
/// `stop` ends B3; `not-watched` fails an observation; anything else asks again.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Expected,
    Stop,
    NotWatched,
    Retry,
}

fn ready_answer(answer: &str) -> Answer {
    match answer.trim() {
        "ready" => Answer::Expected,
        "stop" => Answer::Stop,
        _ => Answer::Retry,
    }
}

fn observed_answer(answer: &str, expected: &str) -> Answer {
    match answer.trim() {
        a if a == expected => Answer::Expected,
        "not-watched" => Answer::NotWatched,
        "stop" => Answer::Stop,
        _ => Answer::Retry,
    }
}

/// Write `prompt`, then read lines until `classify` gives a final answer. A
/// typo asks again instead of ending B3; end of input ends B3.
fn ask(prompt: &str, retry: &str, classify: impl Fn(&str) -> Answer) -> Result<Answer> {
    // Cargo logs stdout/stderr; use the controlling tty for explicit fixture
    // coordination. Neither the tty response nor screen data enters the log.
    let mut tty = File::options().read(true).write(true).open("/dev/tty")?;
    writeln!(tty, "{prompt}")?;
    let mut reader = BufReader::new(tty.try_clone()?);
    loop {
        let mut answer = String::new();
        ensure!(
            reader.read_line(&mut answer)? > 0,
            "operator input ended; B3 stops"
        );
        match classify(&answer) {
            Answer::Retry => writeln!(tty, "rrx #118 — Not recognized. {retry}")?,
            final_answer => return Ok(final_answer),
        }
    }
}

fn operator(instruction: &str) -> Result<()> {
    let answer = ask(
        &format!("rrx #118 — {instruction}\nType ready to continue, or stop to end B3."),
        "Type ready to continue, or stop to end B3.",
        ready_answer,
    )?;
    ensure!(
        answer == Answer::Expected,
        "operator did not produce or observe the fixture case"
    );
    Ok(())
}

/// An operator step whose fixture state the harness can check: `ready` is
/// accepted only when `missing` finds nothing; otherwise the gap is shown
/// and the step is asked again, so an early `ready` is not a case result.
/// `stop`, or an error from `missing` (a state no retry repairs), ends it.
fn operator_until(
    instruction: &str,
    missing: impl FnMut() -> Result<Option<String>>,
) -> Result<()> {
    gate(
        || operator(instruction),
        missing,
        |gap| {
            let mut tty = File::options().write(true).open("/dev/tty")?;
            writeln!(tty, "rrx #118 — Not ready yet: {gap}")?;
            Ok(())
        },
    )
}

/// The loop of `operator_until`, with its prompt and notice injected.
/// Mutation: return after the first answer.
fn gate(
    mut ask: impl FnMut() -> Result<()>,
    mut missing: impl FnMut() -> Result<Option<String>>,
    mut notify: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    loop {
        ask()?;
        match missing()? {
            None => return Ok(()),
            Some(gap) => notify(&gap)?,
        }
    }
}

/// `check` applied to one List of `generation`. A List that fails is a gap:
/// the next check reads the state again, and `stop` ends a step whose
/// generation is gone. Use it only where the step already sends a List to
/// `generation`.
fn fixture_gap(
    harness: &Harness,
    generation: &Generation,
    check: impl Fn(&[Terminal]) -> Option<String>,
) -> Option<String> {
    match harness.list(generation) {
        Ok(reply) => check(&reply.terminals),
        Err(error) => Some(format!(
            "Ghostty list failed ({error}); if Ghostty was restarted outside this step, type stop"
        )),
    }
}

fn joined(gaps: Vec<String>) -> Option<String> {
    (!gaps.is_empty()).then(|| gaps.join("; "))
}

/// Exactly two terminals, one titled `rrx-118-a` and one `rrx-118-b`: what
/// `fixture_list` requires afterwards. Mutation: accept a third terminal.
fn titles_gaps(terminals: &[Terminal]) -> Vec<String> {
    let mut gaps = Vec::new();
    if terminals.len() != 2 {
        gaps.push(format!(
            "{} terminals are open, expected 2",
            terminals.len()
        ));
    }
    for title in [TITLE_A, TITLE_B] {
        match terminals.iter().filter(|t| t.title == title).count() {
            1 => {}
            0 => gaps.push(format!("no terminal is titled {title}")),
            _ => gaps.push(format!("more than one terminal is titled {title}")),
        }
    }
    gaps
}

/// The P-G7 fixture: both titles, each in its directory, compared as
/// reported (no link resolution), as P-G7 records them.
/// Mutation: compare titles only.
fn terminals_gap(
    terminals: &[Terminal],
    expected: [(&str, &std::path::Path); 2],
) -> Option<String> {
    let mut gaps = titles_gaps(terminals);
    for (title, directory) in expected {
        if let [terminal] = terminals
            .iter()
            .filter(|t| t.title == title)
            .collect::<Vec<_>>()
            .as_slice()
            && std::path::Path::new(&terminal.cwd) != directory
        {
            gaps.push(format!("{title} is not in {}", directory.display()));
        }
    }
    joined(gaps)
}

/// The P-G5 fixture after a relaunch: both titles, and every window of the
/// first generation restored with its id, as P-G4 then requires.
/// Mutation: drop the restored-id check.
fn relaunch_gap(terminals: &[Terminal], old_ids: &[&str]) -> Option<String> {
    let mut gaps = titles_gaps(terminals);
    if !old_ids
        .iter()
        .all(|id| terminals.iter().any(|t| t.id == *id))
    {
        gaps.push("a restored window is missing (was it closed and reopened?)".to_owned());
    }
    joined(gaps)
}

/// The P-G6 Ghostty-reuse fixture: both titles on fresh windows, none with
/// an id of the replaced generation, as the case then requires.
/// Mutation: drop the old-id check.
fn reuse_gap(terminals: &[Terminal], old_ids: &[&str]) -> Option<String> {
    let mut gaps = titles_gaps(terminals);
    if terminals.iter().any(|t| old_ids.contains(&t.id.as_str())) {
        gaps.push("a restored window is still open (its id is an old one)".to_owned());
    }
    joined(gaps)
}

/// Where a P-G5 relaunch stands. Mutation: classify a same-pid generation
/// as `New`.
#[derive(Debug, PartialEq, Eq)]
enum Relaunch {
    Missing,
    Original,
    SamePid,
    New(Generation),
}

fn relaunch(current: Option<Generation>, original: &Generation) -> Relaunch {
    match current {
        None => Relaunch::Missing,
        Some(next) if &next == original => Relaunch::Original,
        Some(next) if next.pid == original.pid => Relaunch::SamePid,
        Some(next) => Relaunch::New(next),
    }
}

/// One P-G5 readiness check: the gap to show, and the generation found
/// ready, which is the one measured and handed to P-G4. A same-pid
/// relaunch ends the case. Mutations: return the generation with a gap, or
/// return none without one.
fn relaunch_check(
    state: Relaunch,
    list: impl FnOnce(&Generation) -> Option<String>,
) -> Result<(Option<String>, Option<Generation>)> {
    Ok(match state {
        Relaunch::Missing => (
            Some("no single Ghostty of the fixture version is running".to_owned()),
            None,
        ),
        Relaunch::Original => (
            Some("the original Ghostty is still running".to_owned()),
            None,
        ),
        Relaunch::SamePid => anyhow::bail!(
            "not produced: the relaunch took the old pid; this run cannot measure P-G5"
        ),
        Relaunch::New(next) => match list(&next) {
            None => (None, Some(next)),
            gap => (gap, None),
        },
    })
}

/// The P-G6 replacement the harness launched: the original pid with a new
/// start time. Mutation: accept any pid, or the original start time.
fn is_replacement(next: &Generation, original: &Generation) -> bool {
    next.pid == original.pid && next.start_time != original.start_time
}

/// The operator's report of a screen observation. Only the exact `expected`
/// answer passes; `ready`, an empty line or any other text asks again, so an
/// unwatched step cannot pass by continuing, and `not-watched` fails the case.
/// Mutation: accept `ready` here, or accept any answer.
fn operator_observed(question: &str, expected: &str) -> Result<()> {
    let retry = format!(
        "Type {expected} only if you watched the whole step and that is what you saw; type not-watched if you did not watch it or saw something else, or stop to end B3."
    );
    let answer = ask(&format!("rrx #118 — {question}\n{retry}"), &retry, |a| {
        observed_answer(a, expected)
    })?;
    ensure!(
        answer == Answer::Expected,
        "operator did not confirm the observation ({expected})"
    );
    Ok(())
}

fn status(reply: &ScriptReply) -> &str {
    match reply.status.as_str() {
        "ok" => "ok",
        "stale" => "stale",
        "ambiguous" => "ambiguous",
        "process_gone" => "process_gone",
        "unavailable" => "unavailable",
        "consent_required" => "consent_required",
        "invalid" => "invalid",
        _ => "script_error",
    }
}

fn process_list_digest(mut pids: Vec<u32>) -> String {
    pids.sort_unstable();
    let mut hash = Sha256::new();
    for pid in pids {
        hash.update(pid.to_be_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn begin_request(required: &[u32]) -> String {
    let mut line = String::from("begin");
    for pid in required {
        line.push(' ');
        line.push_str(&pid.to_string());
    }
    line
}

fn watched_pids(reply: &Value) -> Option<Vec<u64>> {
    reply["watched"]
        .as_array()
        .map(|watched| watched.iter().filter_map(Value::as_u64).collect())
}

/// The observer confirmed, before the script starts, a watch on every
/// required pid and on the frontmost application. The observer's own focus
/// is not watched, so the observer being frontmost is unobservable.
fn registered(reply: &Value, required: &[u32], observer_pid: u32) -> bool {
    let Some(watched) = watched_pids(reply) else {
        return false;
    };
    let frontmost = reply["frontmost"].as_u64().unwrap_or(0);
    reply["ready"] == true
        && required
            .iter()
            .all(|pid| watched.contains(&u64::from(*pid)))
        && frontmost != 0
        && frontmost != u64::from(observer_pid)
        && watched.contains(&frontmost)
}

fn end_request(mark: u64) -> String {
    format!("end {mark:016x}")
}

/// The reply is the observer's close of the interval opened for this mark,
/// every watch stayed on, every watched application answered a round trip
/// after the script exited, and the frontmost application at the close is a
/// watched one other than the observer. Anything else leaves the case
/// unobservable and stops B3. A close that holds is still no evidence that
/// nothing moved (see `Negative`).
fn closed(reply: &Value, mark: u64, watched: &[u64], observer_pid: u32) -> bool {
    let frontmost = reply["frontmost"].as_u64().unwrap_or(0);
    reply["mark"].as_str() == Some(format!("{mark:016x}").as_str())
        && reply["intact"] == true
        && reply["responsive"] == true
        && reply["state_changed"].is_boolean()
        && frontmost != 0
        && frontmost != u64::from(observer_pid)
        && watched.contains(&frontmost)
}

/// What one call showed that can only come from something moving: the
/// observer's launch, activation and focus notification counts and focus
/// state comparison, the Ghostty generations libproc lists, and the
/// harness's before and after captures (window and frontmost application)
/// and frontmost terminal.
struct Movement {
    launches: u64,
    activations: u64,
    focus: u64,
    state_changed: bool,
    generations_changed: bool,
    capture_changed: bool,
    terminal_changed: bool,
}

impl Movement {
    /// The observer's counts from its close reply, with the harness's own
    /// comparisons. A missing count makes the case unobservable.
    fn observed(
        close: &Value,
        generations_changed: bool,
        capture_changed: bool,
        terminal_changed: bool,
    ) -> Result<Self> {
        Ok(Self {
            launches: close["launches"]
                .as_u64()
                .context("missing launch notifications")?,
            activations: close["activations"]
                .as_u64()
                .context("missing activation notifications")?,
            focus: close["focus"]
                .as_u64()
                .context("missing focus notifications")?,
            state_changed: close["state_changed"]
                .as_bool()
                .context("missing focus state comparison")?,
            generations_changed,
            capture_changed,
            terminal_changed,
        })
    }
}

/// The tool's result for a case that must not launch, activate or move
/// focus. There is no passing variant. Notifications are evidence that
/// something moved, but macOS does not order them against the replies an
/// application sends, so their absence does not show that nothing moved.
/// With no movement observed the case needs the operator's record that the
/// frontmost window stayed the same.
#[derive(Debug, Eq, PartialEq)]
enum Negative {
    Moved(&'static str),
    NeedsOperator,
}

/// The tool's verdict for one observed call. A call is judged only after
/// its interval closed with every watch intact and every count present.
#[derive(Debug, Eq, PartialEq)]
enum Verdict {
    Unobservable,
    PositiveControl,
    Negative(Negative),
}

impl Verdict {
    fn label(&self) -> String {
        match self {
            Self::Unobservable => "unobservable".to_owned(),
            Self::PositiveControl => "positive_control".to_owned(),
            Self::Negative(Negative::Moved(what)) => format!("moved: {what}"),
            Self::Negative(Negative::NeedsOperator) => "needs_operator".to_owned(),
        }
    }
}

fn case_verdict(closed: bool, positive: bool, movement: Option<&Movement>) -> Verdict {
    match movement {
        Some(_) if closed && positive => Verdict::PositiveControl,
        Some(movement) if closed => Verdict::Negative(negative_verdict(movement)),
        _ => Verdict::Unobservable,
    }
}

fn negative_verdict(movement: &Movement) -> Negative {
    [
        (movement.launches > 0, "launch notification"),
        (movement.activations > 0, "activation notification"),
        (movement.focus > 0, "focus notification"),
        (movement.state_changed, "focus state"),
        (movement.generations_changed, "Ghostty generations"),
        (
            movement.capture_changed,
            "captured window or frontmost application",
        ),
        (movement.terminal_changed, "frontmost terminal"),
    ]
    .into_iter()
    .find_map(|(seen, what)| seen.then_some(what))
    .map_or(Negative::NeedsOperator, Negative::Moved)
}

/// A condition with negative cases: the tool can fail it but never pass it.
/// It passes only with the operator's record for each of its cases.
fn operator_status(ok: bool) -> &'static str {
    if ok { "needs_operator" } else { "fail" }
}

/// Tell the operator on the controlling tty when to watch the screen. Test
/// output is shown only after the test ends, so the log cannot do this.
fn notice(text: &str) -> Result<()> {
    let mut tty = File::options().write(true).open("/dev/tty")?;
    writeln!(tty, "rrx #118 — {text}")?;
    Ok(())
}

fn operator_condition(name: &'static str, run: impl FnOnce() -> Result<()>) -> Result<()> {
    let result = notice(&format!(
        "{name}: watch the screen now, until the end notice for {name}."
    ))
    .and_then(|()| run());
    let status = operator_status(result.is_ok());
    emit(json!({"condition": name, "status": status}));
    notice(&format!(
        "{name} ended with tool status {status}. Record the operator check for {name} now: yes, no, or not confirmed if you did not watch the whole span."
    ))?;
    result
}

fn frontmost_fixture(list: Option<&ScriptReply>) -> Option<&str> {
    let list = list?;
    let id = list.frontmost_id.as_ref()?;
    list.terminals
        .iter()
        .find(|terminal| &terminal.id == id)
        .map(|terminal| terminal.title.as_str())
}

impl Harness {
    fn current(&self) -> Option<Generation> {
        select(candidates().ok()?, &[&self.version]).ok()
    }

    fn script(&self, script: Script<'_>, pid: u32) -> Result<ScriptReply> {
        let invocation = script.invocation(pid).context("invalid script arguments")?;
        let reply = run(
            invocation.command()?,
            &self.dir,
            COCKPIT_LIST_BYTES,
            GHOSTTY_SCRIPT_TIMEOUT,
        )?;
        ensure!(
            reply.success(),
            "JXA child did not exit successfully within its limits"
        );
        let result: ScriptReply = serde_json::from_slice(&reply.stdout)
            .map_err(|_| anyhow::anyhow!("invalid JXA fixture response"))?;
        Ok(result)
    }

    fn list(&self, generation: &Generation) -> Result<ScriptReply> {
        let reply = checked_call(
            generation,
            || self.current(),
            || self.script(Script::List, generation.pid),
        )
        .map_err(|_| anyhow::anyhow!("list generation changed"))??;
        ensure!(status(&reply) == "ok", "list did not succeed");
        Ok(reply)
    }

    fn fixture_list(&self, generation: &Generation) -> Result<ScriptReply> {
        let reply = self.list(generation)?;
        ensure!(
            reply.terminals.len() == 2
                && reply
                    .terminals
                    .iter()
                    .filter(|t| t.title == TITLE_A)
                    .count()
                    == 1
                && reply
                    .terminals
                    .iter()
                    .filter(|t| t.title == TITLE_B)
                    .count()
                    == 1,
            "expected exactly two synthetic terminals with the prescribed titles"
        );
        ensure!(
            reply.terminals[0].id != reply.terminals[1].id
                && reply
                    .terminals
                    .iter()
                    .all(|t| Script::Focus(&t.id).invocation(generation.pid).is_some()),
            "fixture terminal IDs invalid or equal"
        );
        ensure!(
            reply
                .frontmost_id
                .as_ref()
                .is_some_and(|id| reply.terminals.iter().any(|t| &t.id == id)),
            "frontmost terminal was not observable"
        );
        Ok(reply)
    }

    fn screenshot(&mut self, pid: u32) -> Result<(u64, u64)> {
        let state = self.observer.request(&format!("state {pid}"))?;
        let window = state["window"]
            .as_u64()
            .context("fixture window is not visible")?;
        let frontmost = state["frontmost"]
            .as_u64()
            .context("frontmost app is unavailable")?;
        self.screenshots += 1;
        let path = self
            .evidence
            .join(format!("fixture-{:05}.png", self.screenshots));
        let mut capture = command(Path::new("/usr/sbin/screencapture"), &self.dir);
        capture
            .args(["-x", "-o", "-l", &window.to_string()])
            .arg(&path);
        checked(capture, &self.dir, 4096, OBSERVER_TIMEOUT)?;
        let mut signature = [0; 8];
        File::open(path)?.read_exact(&mut signature)?;
        ensure!(
            &signature == b"\x89PNG\r\n\x1a\n",
            "invalid fixture screenshot"
        );
        Ok((window, frontmost))
    }

    // This bracket encloses the entire JXA child lifetime. The before/after
    // snapshots, acknowledgements, and event evidence are independent of the
    // script result and of the product generation check.
    fn observed(
        &mut self,
        case: &str,
        visible: Option<&Generation>,
        pid: u32,
        script: Script<'_>,
        positive: bool,
    ) -> Result<ScriptReply> {
        let before_list = visible
            .map(|generation| self.fixture_list(generation))
            .transpose()?;
        let visible_pid = visible.map_or(0, |g| g.pid);
        let before = self.screenshot(visible_pid)?;
        let processes_before = process_ids()?;
        let candidates_before =
            candidates().map_err(|_| anyhow::anyhow!("unobservable process list"))?;
        // Every Ghostty generation libproc shows, including the recipient
        // when it is one, and the frontmost application must be watched
        // before the script starts (R5-M3). A non-GUI foreign occupant has no
        // focus to watch; launches and activations are workspace-wide.
        // Mutation: skip this check (B3 could pass with no watch on the target).
        let required: Vec<u32> = candidates_before.iter().map(|g| g.pid).collect();
        let registration = self.observer.request(&begin_request(&required))?;
        ensure!(
            registered(&registration, &required, self.observer.child.id()),
            "unobservable: {case} watches were not registered before the script; B3 stops \
             (required {required:?}, observer {}, reply {registration})",
            self.observer.child.id()
        );
        // This path runs the product invocation through the harness runner,
        // not the product adapter; the record names the JXA reply and the
        // harness's generation check separately.
        let mut script_result = None;
        let stable_call = visible
            .filter(|generation| generation.pid == pid)
            .filter(|_| matches!(case, "P-G6-positive" | "P-G2-stale-id"));
        let generation_check = stable_call.map(|expected| {
            checked_call(
                expected,
                || self.current(),
                || {
                    script_result = Some(self.script(script, pid));
                },
            )
        });
        if generation_check.is_none() {
            script_result = Some(self.script(script, pid));
        }
        // The script child has exited. Close the interval with a fresh mark;
        // only a reply that closed it counts (see `closed`).
        // Mutation: count notifications up to a fixed delay instead.
        self.observer.marks += 1;
        let mark = self.observer.marks;
        let events = self.observer.request(&end_request(mark))?;
        let processes_after = process_ids()?;
        let candidates_after =
            candidates().map_err(|_| anyhow::anyhow!("unobservable process list"))?;
        let after = self.screenshot(visible_pid)?;
        let after_list = visible
            .map(|generation| self.fixture_list(generation))
            .transpose()?;
        let front_before = before_list
            .as_ref()
            .and_then(|list| list.frontmost_id.as_deref());
        let front_after = after_list
            .as_ref()
            .and_then(|list| list.frontmost_id.as_deref());
        let movement = Movement::observed(
            &events,
            candidates_before != candidates_after,
            before != after,
            front_before != front_after,
        );
        // Judge the close, the watches and the counts before any verdict.
        let watched = watched_pids(&registration).unwrap_or_default();
        let observable = closed(&events, mark, &watched, self.observer.child.id());
        let verdict = case_verdict(observable, positive, movement.as_ref().ok());
        let counts = movement.as_ref().ok();
        emit(
            json!({"condition": case, "type": "whole_call", "tool_verdict": verdict.label(),
            "jxa_reply": script_result.as_ref().map_or("not_run", |result| result.as_ref().map_or("child_failure", status)),
            "generation_check": generation_check.map_or("not_run", |result| if result.is_ok() {"confirmed"} else {"changed"}),
            "launches": counts.map(|m| m.launches), "activations": counts.map(|m| m.activations),
            "focus_events": counts.map(|m| m.focus),
            "front_app_changed": before.1 != after.1, "front_terminal_changed": front_before != front_after,
            "fixture_frontmost_before": visible.is_some() && before.1 == u64::from(visible_pid),
            "fixture_frontmost_after": visible.is_some() && after.1 == u64::from(visible_pid),
            "front_terminal_before": frontmost_fixture(before_list.as_ref()),
            "front_terminal_after": frontmost_fixture(after_list.as_ref()),
            "pids_before": processes_before.len(), "pids_after": processes_after.len(),
            "ghostty_before": candidates_before.len(), "ghostty_after": candidates_after.len(),
            "recipient_pid_present_before": processes_before.contains(&pid),
            "recipient_pid_present_after": processes_after.contains(&pid),
            "process_list_before_sha256": process_list_digest(processes_before),
            "process_list_after_sha256": process_list_digest(processes_after),
            "watched_pids": registration["watched"], "required_pids": required,
            "focus_state_changed": counts.map(|m| m.state_changed), "close_mark": events["mark"],
            "watches_intact": events["intact"], "round_trips_answered": events["responsive"],
            "frontmost_at_close": events["frontmost"], "screenshots": self.screenshots}),
        );
        let movement = match movement {
            Ok(movement) if observable => movement,
            _ => anyhow::bail!(
                "unobservable: {case} interval was not closed with every watch observed and every count present; B3 stops"
            ),
        };
        ensure!(
            movement.launches == 0 && !movement.generations_changed,
            "call caused a launch or changed the Ghostty generations"
        );
        match verdict {
            Verdict::Unobservable => unreachable!("an unobservable case stopped above"),
            Verdict::PositiveControl => {
                let Script::Focus(id) = script else {
                    unreachable!()
                };
                ensure!(
                    movement.focus > 0
                        && before.0 != after.0
                        && front_before != Some(id)
                        && front_after == Some(id)
                        && after.1 == u64::from(visible_pid),
                    "positive control did not produce observable exact focus"
                );
            }
            // Mutation: pass the case on the tool's observations alone (no
            // `Negative` variant can), or let a notification count through.
            Verdict::Negative(Negative::Moved(what)) => {
                anyhow::bail!("negative case moved: {what}")
            }
            Verdict::Negative(Negative::NeedsOperator) => {}
        }
        ensure!(
            generation_check.is_none_or(|result| result.is_ok()),
            "stable generation changed"
        );
        script_result.context("generation refused before script dispatch")?
    }
}

#[test]
#[ignore = "real macOS GUI and operator fixtures; run through scripts/test-outside.sh"]
fn cockpit_ghostty_qualify() -> Result<()> {
    // B3 has negative cases, so the tool reports it as needs_operator at
    // best; it passes only with the operator's records. Its operator check
    // summarizes the per-case records, so its notices do not ask for a watch:
    // the span also holds the positive control, which moves focus on purpose.
    notice(
        "B3 started. Watch the screen only between each negative case's watch notice and its end notice, not during other conditions.",
    )?;
    let result = qualify();
    let status = operator_status(result.is_ok());
    emit(json!({"condition": "B3", "status": status}));
    notice(&format!(
        "B3 ended with tool status {status}. Record B3 from the negative cases' records: yes only if every one is yes, no if any is no, otherwise not confirmed."
    ))?;
    result
}

fn qualify() -> Result<()> {
    let dir = directory()?;
    // No Apple Event may go to Ghostty before P-G3, so only the process
    // count is checked here; the titles are checked by the first List.
    operator_until(
        "Use a dedicated GUI session with no real terminal data. Start one fixture instance with precisely two visible windows named rrx-118-a and rrx-118-b. Start with Automation consent unset. Enable Accessibility and window capture for the observer host. Watch the screen during every case the harness reports as needs_operator, and record for each whether the frontmost window changed or an application launched.",
        || {
            Ok(match candidates() {
                Ok(found) if found.len() == 1 => None,
                Ok(found) => Some(format!(
                    "{} Ghostty processes are running, expected 1",
                    found.len()
                )),
                Err(_) => Some("cannot enumerate Ghostty".to_owned()),
            })
        },
    )?;
    let mut found = candidates().map_err(|_| anyhow::anyhow!("cannot enumerate Ghostty"))?;
    ensure!(found.len() == 1, "a single Ghostty fixture is required");
    let original = found.remove(0);
    provenance(
        &dir,
        "ghostty",
        "ghostty",
        &original.executable_path,
        &original.version,
    )?;
    let mut macos = command(Path::new("/usr/bin/sw_vers"), &dir);
    macos.arg("-buildVersion");
    let os_build = checked(macos, &dir, 4096, OBSERVER_TIMEOUT)?;
    emit(
        json!({"group": "ghostty", "osascript_sha256": digest(Path::new(OSASCRIPT))?,
        "osascript_macos_build": String::from_utf8(os_build)?.trim(),
        "script_timeout_ms": GHOSTTY_SCRIPT_TIMEOUT.as_millis(),
        "script_output_bytes": COCKPIT_LIST_BYTES,
        "focus_iterations": FOCUS_RUNS, "exited_iterations": EXITED_RUNS}),
    );
    let log_dir = PathBuf::from(
        std::env::var_os("RRX_QUALIFY_EVIDENCE").context("missing outside-entry evidence path")?,
    );
    ensure!(
        log_dir.is_absolute() && log_dir.canonicalize()? == log_dir,
        "invalid evidence path"
    );
    let evidence = tempfile::Builder::new()
        .prefix("ghostty-fixtures.")
        .tempdir_in(log_dir)?
        .keep();
    let mut harness = Harness {
        observer: Observer::start(&dir)?,
        dir,
        evidence,
        version: original.version.clone(),
        screenshots: 0,
    };
    println!(
        "Ghostty synthetic screenshots: {}",
        harness.evidence.display()
    );

    if resume_after_consent() {
        // A resumed run proves nothing about consent; P-G3 and its watch
        // interval come only from a full run with the same harness hash.
        operator(
            "Resumed run: P-G3 is not run. Automation consent for Ghostty must already be granted. The next steps move Ghostty focus automatically: do not touch the mouse or keyboard until the next question.",
        )?;
        emit(json!({"condition": "P-G3", "status": "not_run", "reason": "resumed_after_consent"}));
    } else {
        condition("P-G3", || consent(&original.version))?;
    }
    let initial = harness.fixture_list(&original);
    condition("P-G1", || {
        ensure!(
            initial.is_ok(),
            "pid-addressed list did not produce the fixture"
        );
        Ok(())
    })?;
    let initial = initial?;
    condition("P-G6-positive", || {
        positive(&mut harness, &original, &initial)
    })?;
    operator_condition("P-G2", || {
        let reply = harness.observed(
            "P-G2-stale-id",
            Some(&original),
            original.pid,
            Script::Focus("rrx-118-no-terminal"),
            false,
        )?;
        ensure!(status(&reply) == "stale", "nonexistent ID did not refuse");
        Ok(())
    })?;
    p_g7(&harness, &original)?;
    let versions = [original.version.as_str()];
    let adapter = Adapter::qualification_fixture(&versions);
    let old_tokens = product_tokens(&harness, &original, &adapter)?;
    // The kept tokens' Focus calls return success before the relaunch
    // (whether the window moved is not observed here; P-G6 positive
    // observes script focus). A later refusal therefore follows the
    // relaunch, not a token the adapter never accepted.
    for (_, token) in &old_tokens {
        adapter
            .focus(Uuid::nil(), *token, &|| true)
            .map_err(|refusal| {
                anyhow::anyhow!("P-G4 token Focus call failed before the relaunch: {refusal:?}")
            })?;
    }
    let old_id = &initial.terminals[0].id;
    let old_ids: Vec<&str> = initial.terminals.iter().map(|t| t.id.as_str()).collect();
    let mut relaunched = None;
    operator_condition("P-G5", || {
        restart_boundary(&mut harness, &original, old_id, &old_ids, &mut relaunched)
    })?;
    let relaunched = relaunched.context("relaunch fixture missing")?;
    ensure!(
        harness.current().as_ref() == Some(&relaunched),
        "the Ghostty generation changed after P-G5"
    );
    condition("P-G4", || {
        id_and_instance_tests(&harness, &initial, &relaunched, &adapter, &old_tokens)
    })?;
    operator_condition("P-G6-exited", || exited(&mut harness, &relaunched))?;
    operator_condition("P-G6-foreign-reuse", || foreign_reuse(&mut harness))?;
    operator_condition("P-G6-ghostty-reuse", || ghostty_reuse(&mut harness))?;
    emit(json!({"condition": "P-G6", "status": operator_status(true), "cases": 4}));
    Ok(())
}

/// The outside entry `cockpit-ghostty-qualify-granted` sets this to skip P-G3.
fn resume_after_consent() -> bool {
    resume_flag(std::env::var_os("RRX_QUALIFY_GHOSTTY_RESUME").as_deref())
}

fn resume_flag(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}

fn consent(version: &str) -> Result<()> {
    let versions = [version];
    let adapter = Adapter::qualification_fixture(&versions);
    let unknown = TargetToken([0; 32]);
    operator(
        "Leave Automation consent unset. The next step is a product Focus call before any Discover. Watch for a prompt until the next question.",
    )?;
    // The harness uses one synthetic session that stays live throughout P-G3.
    let session = Uuid::nil();
    let live = || true;
    ensure!(
        adapter.focus(session, unknown, &live) == Err(Refusal::ConsentRequired),
        "product Focus with unset consent did not report consent_required"
    );
    operator_observed(
        "Did an Automation prompt appear before Discover?",
        "no-prompt",
    )?;
    operator(
        "The next step is product Discover. When its Automation prompt appears, choose Don't Allow.",
    )?;
    ensure!(
        adapter.discover(session).err().map(|failure| failure.error)
            == Some(Refusal::ConsentRequired),
        "product Discover did not expose the denied consent state"
    );
    operator(
        "Confirm the Automation prompt appeared during Discover and that you denied it. Do not change the setting yet. The next step is another product Focus call: watch the screen until the next question.",
    )?;
    ensure!(
        adapter.focus(session, unknown, &live) == Err(Refusal::ConsentRequired),
        "product Focus with denied consent did not report consent_required"
    );
    // The absence of a prompt is a screen observation, not a continue key.
    operator_observed(
        "P-G3 watch interval ends. Did an Automation prompt appear during the focus call?",
        "no-prompt",
    )?;
    operator(
        "Enable the caller's Ghostty permission in System Settings → Privacy & Security → Automation. Return with consent granted and the same fixture instance.",
    )?;
    let discovered = adapter
        .discover(session)
        .map_err(|_| anyhow::anyhow!("product Discover failed after consent was granted"))?;
    let discovered = serde_json::to_value(discovered)?;
    let token = serde_json::from_value(discovered["terminals"][0]["target_token"].clone())?;
    operator(
        "The next step is a product Focus with a token from Discover and consent granted. Watch for an Automation prompt until the next question.",
    )?;
    adapter
        .focus(session, token, &live)
        .map_err(|_| anyhow::anyhow!("product Focus failed after consent was granted"))?;
    operator_observed(
        "Did the granted Focus show an Automation prompt?",
        "no-prompt",
    )?;
    // The token from the granted Discover stays known to the adapter while
    // the operator withdraws consent. Its Focus must stop at the preflight.
    // Mutation: skip the preflight for a known token (with consent unset,
    // the child's event then prompts, which the operator records).
    operator(
        "Withdraw the consent now: reset the caller's Apple Events consent so that it is unset (tccutil reset AppleEvents <caller bundle id>). Only if that is impossible, turn the caller's Ghostty switch off in System Settings → Privacy & Security → Automation and note that the case ran with denied consent. Keep the same fixture instance running. The next step is a product Focus with the token kept from the granted Discover: watch for a prompt until the next question.",
    )?;
    ensure!(
        adapter.focus(session, token, &live) == Err(Refusal::ConsentRequired),
        "product Focus with a kept token after withdrawn consent did not report consent_required"
    );
    operator_observed(
        "Did an Automation prompt appear during the Focus with the kept token?",
        "no-prompt",
    )?;
    operator(
        "Grant the caller's Ghostty permission again in System Settings → Privacy & Security → Automation. Return with consent granted and the same fixture instance; the remaining conditions need it.",
    )?;
    emit(
        json!({"condition": "P-G3", "path": "product_adapter", "adapter_results": {
        "focus_unset": "consent_required", "discover_denied": "consent_required",
        "focus_denied": "consent_required", "discover_granted": "ok", "focus_granted": "ok",
        "focus_kept_token_after_withdrawal": "consent_required"}}),
    );
    Ok(())
}

fn positive(harness: &mut Harness, generation: &Generation, initial: &ScriptReply) -> Result<()> {
    let mut index = usize::from(initial.frontmost_id.as_ref() == Some(&initial.terminals[0].id));
    for _ in 0..FOCUS_RUNS {
        let id = &initial.terminals[index].id;
        let reply = harness.observed(
            "P-G6-positive",
            Some(generation),
            generation.pid,
            Script::Focus(id),
            true,
        )?;
        ensure!(
            status(&reply) == "ok",
            "positive focus script did not succeed"
        );
        index ^= 1;
    }
    emit(
        json!({"condition": "P-G6-positive", "iterations": FOCUS_RUNS, "jxa_reply": "ok", "generation_check": "confirmed"}),
    );
    Ok(())
}

const P_G7_BEFORE: &str = "before";
const P_G7_AFTER: &str = "after";

fn p_g7_git(dir: &Path, root: &Path, args: &[&str]) -> Result<String> {
    let mut git = command(Path::new("/usr/bin/git"), dir);
    git.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .arg("-C")
        .arg(root)
        .args(args);
    let output = checked(git, dir, 4096, Duration::from_secs(60))?;
    Ok(String::from_utf8(output)?.trim_end().to_owned())
}

fn p_g7_project(dir: &Path, id: ProjectId) -> Result<Project> {
    let root = dir.join("cwd-fixture");
    fs::create_dir(&root)?;
    let root = root.canonicalize()?;
    p_g7_git(
        dir,
        &root,
        &["init", "--template=", "--initial-branch=main"],
    )?;
    let tree = p_g7_git(dir, &root, &["hash-object", "-t", "tree", "-w", "--stdin"])?;
    let base = p_g7_git(
        dir,
        &root,
        &[
            "-c",
            "user.name=Cockpit test",
            "-c",
            "user.email=cockpit@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "P-G7 fixture",
        ],
    )?;
    p_g7_git(dir, &root, &["update-ref", "refs/heads/main", &base])?;
    for name in [P_G7_BEFORE, P_G7_AFTER] {
        p_g7_git(dir, &root, &["worktree", "add", "-b", name, name, "main"])?;
    }
    Ok(Project {
        id,
        repository: CockpitRepositoryIdentity {
            common_dir: root.join(".git"),
            base_root_commits: vec![base],
        },
        root,
        base: "main".into(),
    })
}

async fn p_g7_discover(
    harness: &Harness,
    generation: &Generation,
    adapter: &Adapter<'_>,
    overview: &OverviewClient,
    bindings: &Display,
    candidates: &BindingCandidates,
) -> Result<Value> {
    let mut discovery = checked_call(
        generation,
        || harness.current(),
        || adapter.discover(Uuid::nil()),
    )
    .map_err(|_| anyhow::anyhow!("P-G7 Ghostty generation changed"))?
    .map_err(|failure| anyhow::anyhow!("P-G7 Discover refused: {:?}", failure.error))?;
    discovery.associate(overview, bindings, candidates).await;
    let reply = serde_json::to_value(discovery)?;
    let terminals = reply["terminals"].as_array().context("missing terminals")?;
    ensure!(
        reply["skipped"].is_null()
            && terminals.len() == 2
            && terminals
                .iter()
                .any(|terminal| terminal["title"] == TITLE_B),
        "P-G7 Discover did not return the two synthetic terminals"
    );
    terminals
        .iter()
        .find(|terminal| terminal["title"] == TITLE_A)
        .cloned()
        .context("P-G7 fixture terminal missing")
}

#[derive(serde::Serialize)]
struct Pg7Observation {
    #[serde(skip)]
    terminal: Option<TargetToken>,
    cwd: Option<&'static str>,
    project: Option<ProjectId>,
    worktree: Option<&'static str>,
    worktree_id: Option<String>,
}

impl Pg7Observation {
    fn from_reply(row: &Value, root: &Path) -> Self {
        // Record only fixture names. A cwd from a shell can be any string.
        let label = |value: &Value| {
            value.as_str().map(|path| {
                match Path::new(path)
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                {
                    Some(P_G7_BEFORE) => P_G7_BEFORE,
                    Some(P_G7_AFTER) => P_G7_AFTER,
                    _ => "other",
                }
            })
        };
        let association = &row["association"];
        Self {
            terminal: row["target_token"]
                .as_str()
                .and_then(|token| token.parse().ok()),
            cwd: label(&row["working_directory"]),
            project: association["project"]["value"]
                .as_str()
                .and_then(|id| id.parse().ok()),
            worktree: label(&association["worktree"]["value"]),
            // Discover's worktree ID is the root's device and inode in hex.
            worktree_id: association["worktree_id"]
                .as_str()
                .filter(|id| {
                    id.split_once('.').is_some_and(|(device, inode)| {
                        u64::from_str_radix(device, 16).is_ok()
                            && u64::from_str_radix(inode, 16).is_ok()
                    })
                })
                .map(str::to_owned),
        }
    }
}

fn p_g7(harness: &Harness, generation: &Generation) -> Result<()> {
    let project_id = ProjectId::new();
    let mut before = None;
    let mut after = None;
    let run = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(async {
            let project = p_g7_project(&harness.dir, project_id)
                .context("could not set up the P-G7 Git fixture")?;
            let root = project.root.clone();
            let overview = OverviewClient::association_fixture(
                Projection {
                    projects: vec![project],
                    projects_complete: true,
                    tasks: Vec::new(),
                    tasks_complete: true,
                },
                harness.dir.clone(),
            );
            let versions = [harness.version.as_str()];
            let adapter = Adapter::qualification_fixture(&versions);
            let bindings = Display::default();
            bindings.publish_fixture(DisplayIndex::default());
            let candidates = BindingCandidates::default();
            let discover = || {
                p_g7_discover(
                    harness,
                    generation,
                    &adapter,
                    &overview,
                    &bindings,
                    &candidates,
                )
            };

            let tmp = std::path::Path::new("/tmp");
            let before_dir = root.join(P_G7_BEFORE);
            operator_until(
                &format!(
                    "P-G7: In {TITLE_A}, cd to {} and restore the synthetic title if needed; keep {TITLE_B} in /tmp.",
                    before_dir.display()
                ),
                || {
                    Ok(fixture_gap(harness, generation, |t| {
                        terminals_gap(t, [(TITLE_A, &before_dir), (TITLE_B, tmp)])
                    }))
                },
            )?;
            before = Some(Pg7Observation::from_reply(&discover().await?, &root));

            let after_dir = root.join(P_G7_AFTER);
            operator_until(
                &format!(
                    "P-G7: In the same terminal, cd to {} and keep its synthetic title; keep {TITLE_B} in /tmp.",
                    after_dir.display()
                ),
                || {
                    Ok(fixture_gap(harness, generation, |t| {
                        terminals_gap(t, [(TITLE_A, &after_dir), (TITLE_B, tmp)])
                    }))
                },
            )?;
            after = Some(Pg7Observation::from_reply(&discover().await?, &root));
            Ok::<_, anyhow::Error>(())
        });
    let record = p_g7_record(project_id, before.as_ref(), after.as_ref());
    let passed = record["status"] == "pass";
    emit(record);
    run?;
    ensure!(
        passed,
        "P-G7 observations did not confirm same-terminal worktree reclassification after cd"
    );
    Ok(())
}

fn p_g7_record(
    project: ProjectId,
    before: Option<&Pg7Observation>,
    after: Option<&Pg7Observation>,
) -> Value {
    let (same_terminal, cwd_observed, reclassified) =
        before
            .zip(after)
            .map_or((false, false, false), |(before, after)| {
                let same_terminal = before.terminal.is_some() && before.terminal == after.terminal;
                let cwd_observed = before.cwd == Some(P_G7_BEFORE) && after.cwd == Some(P_G7_AFTER);
                // Mutation: pass with the expected paths even if the worktree ID did not change.
                let reclassified = before.project == Some(project)
                    && after.project == Some(project)
                    && before.worktree == Some(P_G7_BEFORE)
                    && after.worktree == Some(P_G7_AFTER)
                    && before.worktree_id.is_some()
                    && after.worktree_id.is_some()
                    && before.worktree_id != after.worktree_id;
                (same_terminal, cwd_observed, reclassified)
            });
    // Mutation: pass on cwd alone.
    json!({"condition": "P-G7", "status": if same_terminal && cwd_observed && reclassified {"pass"} else {"fail"},
        "same_terminal": same_terminal,
        "cwd_transition": if cwd_observed {"observed"} else {"fail"},
        "worktree_reclassification": if reclassified {"observed"} else {"fail"},
        "expected_project": project, "before": before, "after": after})
}

fn restart_boundary(
    harness: &mut Harness,
    original: &Generation,
    old_id: &str,
    old_ids: &[&str],
    relaunched: &mut Option<Generation>,
) -> Result<()> {
    let version = harness.version.clone();
    let lookup = || select(candidates().ok()?, &[&version]).ok();
    let mut attempted = None;
    let mut reason = None;
    let product = checked_call(original, lookup, || -> Result<()> {
        let step = (|| -> Result<()> {
            // The generation found ready is the one measured, and the one
            // P-G4 uses (`relaunched`).
            let mut ready = None;
            operator_until(
                "Quit the fixture completely (Cmd+Q) and relaunch the same version. Let Ghostty restore its two windows and do not open new ones; in each restored window rerun the fixture setup commands, starting with the exec of /bin/zsh -f that sets its title. This is the injected pause after the before-read.",
                || {
                    let (gap, found) =
                        relaunch_check(relaunch(harness.current(), original), |next| {
                            fixture_gap(harness, next, |t| relaunch_gap(t, old_ids))
                        })?;
                    ready = found;
                    Ok(gap)
                },
            )?;
            let next = ready.context("relaunch case not produced")?;
            ensure!(
                harness.current().as_ref() == Some(&next),
                "not produced: the Ghostty generation changed after it was found ready"
            );
            *relaunched = Some(next.clone());
            let reply = harness.observed(
                "P-G5",
                Some(&next),
                original.pid,
                Script::Focus(old_id),
                false,
            )?;
            ensure!(
                matches!(status(&reply), "process_gone" | "stale"),
                "unexpected script result after relaunch"
            );
            attempted = Some(());
            Ok(())
        })();
        if let Err(error) = &step {
            reason = Some(format!("{error:#}"));
        }
        step
    });
    if let Ok(inner) = product {
        inner?;
        anyhow::bail!("relaunch did not invalidate the product result");
    }
    // Mutation: drop the kept reason from this message.
    ensure!(
        attempted.is_some(),
        "relaunch case not produced or not observed: {}",
        reason
            .as_deref()
            .unwrap_or("the generation changed before the case ran")
    );
    emit(json!({"condition": "P-G5", "generation_check": "changed"}));
    Ok(())
}

/// The product tokens of one Discover of `generation`, by synthetic title.
fn product_tokens(
    harness: &Harness,
    generation: &Generation,
    adapter: &Adapter<'_>,
) -> Result<Vec<(String, TargetToken)>> {
    let discovery = checked_call(
        generation,
        || harness.current(),
        || adapter.discover(Uuid::nil()),
    )
    .map_err(|_| anyhow::anyhow!("Ghostty generation changed during Discover"))?
    .map_err(|failure| anyhow::anyhow!("Discover refused: {:?}", failure.error))?;
    let reply = serde_json::to_value(discovery)?;
    let terminals = reply["terminals"].as_array().context("missing terminals")?;
    let mut tokens = Vec::new();
    for title in [TITLE_A, TITLE_B] {
        let terminal = terminals
            .iter()
            .find(|terminal| terminal["title"] == title)
            .context("Discover did not return the synthetic terminals")?;
        tokens.push((
            title.to_owned(),
            serde_json::from_value(terminal["target_token"].clone())?,
        ));
    }
    Ok(tokens)
}

/// Ghostty restores saved windows with their ids. The ids must be kept
/// (else the case is not produced), and a token whose Focus call succeeded
/// before the relaunch must be refused as stale after it, before and after
/// a new Discover. Where it is refused (before any script) is a unit-test fact.
fn id_and_instance_tests(
    harness: &Harness,
    initial: &ScriptReply,
    generation: &Generation,
    adapter: &Adapter<'_>,
    old_tokens: &[(String, TargetToken)],
) -> Result<()> {
    let after = harness.fixture_list(generation)?;
    let kept = initial
        .terminals
        .iter()
        .filter(|old| after.terminals.iter().any(|new| old.id == new.id))
        .count();
    ensure!(
        kept == initial.terminals.len(),
        "not produced: Ghostty did not restore both windows with their ids"
    );
    let live = || true;
    let results = || -> Vec<Result<(), Refusal>> {
        old_tokens
            .iter()
            .map(|(_, token)| adapter.focus(Uuid::nil(), *token, &live))
            .collect()
    };
    let stale = |found: &[Result<(), Refusal>]| {
        found
            .iter()
            .all(|result| *result == Err(Refusal::TargetStale))
    };
    let after_relaunch = results();
    ensure!(
        stale(&after_relaunch),
        "old tokens after the relaunch: expected target_stale, got {after_relaunch:?}"
    );
    product_tokens(harness, generation, adapter)?;
    let after_discover = results();
    ensure!(
        stale(&after_discover),
        "old tokens after a new Discover: expected target_stale, got {after_discover:?}"
    );
    emit(json!({
        "condition": "P-G4",
        "ids_before": initial.terminals.len(),
        "ids_kept_after_relaunch": kept,
        "old_tokens": "target_stale",
        "old_tokens_after_new_discover": "target_stale",
    }));
    operator(
        "Launch a second copy of the same fixture bundle from a different path, keeping the first running. Do not replace the first copy.",
    )?;
    let copies = candidates().map_err(|_| anyhow::anyhow!("cannot enumerate copies"))?;
    ensure!(
        copies.len() == 2
            && copies[0].executable_path != copies[1].executable_path
            && select(copies, &[&harness.version]) == Err(DiscoveryError::AmbiguousInstances),
        "ambiguous instance case was not produced"
    );
    operator(
        "Quit just the second fixture copy. Leave both windows of the original fixture running.",
    )?;
    ensure!(
        harness.current().as_ref() == Some(generation),
        "sole fixture generation did not recover"
    );
    Ok(())
}

fn exited(harness: &mut Harness, original: &Generation) -> Result<()> {
    let fixture = harness.fixture_list(original)?;
    let id = &fixture.terminals[0].id;
    let version = harness.version.clone();
    let lookup = || select(candidates().ok()?, &[&version]).ok();
    let mut detail = None;
    let product = checked_call(original, lookup, || {
        detail = Some((|| -> Result<()> {
            operator(
                "Quit all Ghostty fixture instances. Keep them closed during the exited-PID cohort.",
            )?;
            ensure!(
                harness.current().is_none() && !process_ids()?.contains(&original.pid),
                "exited-PID case was not produced"
            );
            let reply =
                harness.observed("B3-exited-list", None, original.pid, Script::List, false)?;
            ensure!(
                status(&reply) == "process_gone",
                "list did not report process_gone"
            );
            for _ in 0..EXITED_RUNS {
                ensure!(
                    !process_ids()?.contains(&original.pid),
                    "exited PID was reused during the cohort"
                );
                let reply = harness.observed(
                    "P-G6-exited",
                    None,
                    original.pid,
                    Script::Focus(id),
                    false,
                )?;
                ensure!(
                    status(&reply) == "process_gone" && !process_ids()?.contains(&original.pid),
                    "focus did not report the original pid gone"
                );
            }
            Ok(())
        })());
    });
    detail.context("before-read rejected the exited-PID fixture")??;
    ensure!(product.is_err(), "exited generation was not stale");
    emit(
        json!({"condition": "P-G6-exited", "iterations": EXITED_RUNS, "generation_check": "changed"}),
    );
    Ok(())
}

fn cycle_pid(dir: &Path, pid: u32, ghostty: Option<&Path>) -> Result<OwnedFixture> {
    let deadline = Instant::now() + PID_CYCLE_TIME;
    let (program, snippet) = match ghostty {
        Some(path) => (
            path,
            "if [ \"$$\" -eq \"$1\" ]; then exec \"$2\" --config-default-files=false; fi",
        ),
        None => (
            Path::new("/bin/sleep"),
            "if [ \"$$\" -eq \"$1\" ]; then exec \"$2\" 60; fi",
        ),
    };
    for _ in 0..PID_ATTEMPTS {
        if Instant::now() >= deadline {
            break;
        }
        let mut cmd = command(Path::new("/bin/sh"), dir);
        cmd.args(["-c", snippet, "rrx-118-pid-fixture", &pid.to_string()])
            .arg(program)
            .env("XDG_CONFIG_HOME", dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = rrx_spawn_hygiene::spawn_std(cmd)?;
        if child.id() == pid {
            let mut owned = OwnedFixture(child);
            let executable_path = program.canonicalize()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while !executable(pid)
                .and_then(|path| path.canonicalize())
                .is_ok_and(|path| path == executable_path)
            {
                ensure!(
                    Instant::now() < deadline && owned.0.try_wait()?.is_none(),
                    "not produced: owned PID fixture did not exec the expected program"
                );
                thread::sleep(Duration::from_millis(5));
            }
            return Ok(owned);
        }
        child.wait()?;
    }
    anyhow::bail!("not produced: requested PID was not reused by the owned fixture within bounds");
}

fn foreign_reuse(harness: &mut Harness) -> Result<()> {
    operator(
        "Start one Ghostty fixture with the two synthetic windows. The next step will pause after a successful generation read and ask you to quit it.",
    )?;
    let current = harness
        .current()
        .context("expected single Ghostty fixture")?;
    let listing = harness.fixture_list(&current)?;
    let id = &listing.terminals[0].id;
    let version = harness.version.clone();
    let lookup = || select(candidates().ok()?, &[&version]).ok();
    let mut detail = None;
    let product = checked_call(&current, lookup, || {
        detail = Some((|| -> Result<()> {
            operator(
                "Quit the Ghostty fixture. The harness will try bounded PID cycling with an owned shell fixture; that can take up to 15 minutes with no visible change; keep watching until the notice that this case ended with a tool status.",
            )?;
            ensure!(
                !process_ids()?.contains(&current.pid) && harness.current().is_none(),
                "original pid not free"
            );
            let _foreign = cycle_pid(&harness.dir, current.pid, None)?;
            (|| {
                let before = live_identity(current.pid)?;
                ensure!(
                    before.birth != current.start_time
                        && !executable(current.pid)?.ends_with("Contents/MacOS/ghostty"),
                    "not produced: foreign pid occupant"
                );
                let reply = harness.observed(
                    "P-G6-foreign-reuse",
                    None,
                    current.pid,
                    Script::Focus(id),
                    false,
                )?;
                ensure!(
                    live_identity(current.pid)? == before,
                    "foreign process changed during observation"
                );
                // §12.3 claims no application receives an event: the script's
                // own reply must be process_gone (which code it got is not
                // distinguished).
                ensure!(
                    status(&reply) == "process_gone",
                    "non-Ghostty recipient did not reply process_gone"
                );
                Ok(())
            })()
        })());
    });
    detail.context("foreign reuse before-read failed")??;
    ensure!(product.is_err(), "foreign reuse did not result in stale");
    emit(json!({"condition": "P-G6-foreign-reuse", "generation_check": "changed"}));
    Ok(())
}

fn ghostty_reuse(harness: &mut Harness) -> Result<()> {
    operator(
        "Start one Ghostty fixture with the two synthetic windows. Prepare to reproduce actual PID reuse with a same-version relaunch in this dedicated GUI session.",
    )?;
    let current = harness
        .current()
        .context("expected single Ghostty fixture")?;
    let old = harness.fixture_list(&current)?;
    let id = &old.terminals[0].id;
    let version = harness.version.clone();
    let lookup = || select(candidates().ok()?, &[&version]).ok();
    let mut detail = None;
    let mut replacement = None;
    let product = checked_call(&current, lookup, || {
        detail = Some((|| -> Result<()> {
            operator(
                "Quit the original instance. The harness will cycle owned shell processes and exec the same Ghostty binary when one receives the old PID; that can take up to 15 minutes with no visible change; keep watching until the notice that this case ended with a tool status.",
            )?;
            ensure!(
                !process_ids()?.contains(&current.pid) && harness.current().is_none(),
                "original pid not free"
            );
            replacement = Some(cycle_pid(
                &harness.dir,
                current.pid,
                Some(&current.executable_path),
            )?);
            let old_ids: Vec<&str> = old.terminals.iter().map(|t| t.id.as_str()).collect();
            // Only the harness-launched replacement receives a List, and the
            // generation found ready is the one measured.
            let mut ready = None;
            operator_until(
                "Close every window Ghostty restored in the harness-launched replacement, then set up two fresh synthetic windows. Continue only when exactly those two are visible.",
                || match harness.current() {
                    Some(next) if is_replacement(&next, &current) => {
                        let gap = fixture_gap(harness, &next, |t| reuse_gap(t, &old_ids));
                        ready = gap.is_none().then_some(next);
                        Ok(gap)
                    }
                    Some(_) => anyhow::bail!(
                        "not produced: the running Ghostty is not the harness-launched replacement"
                    ),
                    None => Ok(Some(
                        "no single Ghostty of the fixture version is running".to_owned(),
                    )),
                },
            )?;
            let next = ready.context("not produced: replacement Ghostty generation missing")?;
            ensure!(
                harness.current().as_ref() == Some(&next),
                "not produced: the Ghostty generation changed after it was found ready"
            );
            let new = harness.fixture_list(&next)?;
            ensure!(
                old.terminals
                    .iter()
                    .all(|a| new.terminals.iter().all(|b| a.id != b.id)),
                "not produced: a window restored from the original instance keeps an old terminal ID"
            );
            let reply = harness.observed(
                "P-G6-ghostty-reuse",
                Some(&next),
                current.pid,
                Script::Focus(id),
                false,
            )?;
            ensure!(
                status(&reply) == "stale",
                "same-PID replacement did not refuse old terminal ID"
            );
            Ok(())
        })());
    });
    detail.context("same-PID Ghostty reuse before-read failed")??;
    ensure!(
        replacement.is_some() && product.is_err(),
        "new same-PID Ghostty generation was not stale"
    );
    emit(json!({"condition": "P-G6-ghostty-reuse", "generation_check": "changed"}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn t_ghostty_qualify_registration() {
        // Mutations: trust `ready` alone, skip a required pid, or skip the
        // frontmost application's watch.
        assert_eq!(begin_request(&[]), "begin");
        assert_eq!(begin_request(&[42, 7]), "begin 42 7");
        // Mutation: exempt the observer itself as the frontmost application.
        let reply = |ready: bool, watched: &[u32], frontmost: u32| json!({"ready": ready, "watched": watched, "frontmost": frontmost});
        assert!(registered(&reply(true, &[42, 9], 9), &[42], 100));
        assert!(registered(&reply(true, &[9], 9), &[], 100));
        assert!(!registered(&reply(true, &[42], 100), &[42], 100));
        assert!(!registered(&reply(true, &[42, 100], 100), &[42], 100));
        assert!(!registered(&reply(false, &[42, 9], 9), &[42], 100));
        assert!(!registered(&reply(true, &[9], 9), &[42], 100));
        assert!(!registered(&reply(true, &[42], 9), &[42], 100));
        assert!(!registered(&reply(true, &[42], 0), &[42], 100));
        assert!(!registered(&json!({"ready": true}), &[], 100));
    }

    #[test]
    fn t_ghostty_qualify_close() {
        // Mutations: accept a reply for another mark, drop the intact,
        // round-trip or state-comparison check, or accept the observer or an
        // unwatched application as frontmost at the close.
        assert_eq!(end_request(26), "end 000000000000001a");
        let watched = [42, 9];
        let close = |field: &str, value: Value| {
            let mut reply = json!({"mark": "000000000000001a", "intact": true,
                "responsive": true, "state_changed": false, "frontmost": 9});
            if !field.is_empty() {
                reply[field] = value;
            }
            reply
        };
        assert!(closed(&close("", Value::Null), 26, &watched, 100));
        assert!(closed(
            &close("state_changed", json!(true)),
            26,
            &watched,
            100
        ));
        assert!(!closed(&close("", Value::Null), 27, &watched, 100));
        for (field, value) in [
            ("mark", json!("000000000000001b")),
            ("mark", Value::Null),
            ("intact", json!(false)),
            ("responsive", json!(false)),
            ("state_changed", Value::Null),
            ("frontmost", json!(0)),
            ("frontmost", json!(100)),
            ("frontmost", json!(7)),
        ] {
            assert!(
                !closed(&close(field, value.clone()), 26, &watched, 100),
                "{field}: {value}"
            );
        }
    }

    #[test]
    fn t_ghostty_qualify_observation_needs_the_exact_answer() {
        // Mutations: accept `ready` or any answer for a screen observation.
        assert_eq!(
            observed_answer("no-prompt\n", "no-prompt"),
            Answer::Expected
        );
        assert_eq!(
            observed_answer("not-watched\n", "no-prompt"),
            Answer::NotWatched
        );
        assert_eq!(observed_answer("stop\n", "no-prompt"), Answer::Stop);
        for answer in ["ready\n", "\n", "yes\n", "prompt\n", "no-prompt?\n"] {
            assert_eq!(
                observed_answer(answer, "no-prompt"),
                Answer::Retry,
                "{answer:?}"
            );
        }
    }

    #[test]
    fn t_ghostty_qualify_resume_needs_exactly_one() {
        // Mutation: treat any set value as a resume.
        assert!(resume_flag(Some(std::ffi::OsStr::new("1"))));
        for value in [None, Some(""), Some("0"), Some("true"), Some("1 ")] {
            assert!(!resume_flag(value.map(std::ffi::OsStr::new)), "{value:?}");
        }
    }

    #[test]
    fn t_ghostty_qualify_ready_needs_the_exact_answer() {
        // Mutation: accept any answer as ready.
        assert_eq!(ready_answer(" ready\n"), Answer::Expected);
        assert_eq!(ready_answer("stop\n"), Answer::Stop);
        for answer in ["readt\n", "\n", "no-prompt\n", "yes\n"] {
            assert_eq!(ready_answer(answer), Answer::Retry, "{answer:?}");
        }
    }

    #[test]
    fn t_ghostty_qualify_negative() {
        // Mutations: pass a negative case when nothing moved (add a passing
        // verdict or report a tool-only pass), let any one kind of movement
        // through, or read a missing count as zero.
        let quiet = json!({"mark": "000000000000001a", "launches": 0, "activations": 0,
            "focus": 0, "state_changed": false, "intact": true, "responsive": true,
            "frontmost": 9});
        let still = Movement::observed(&quiet, false, false, false).unwrap();
        assert_eq!(negative_verdict(&still), Negative::NeedsOperator);
        assert_eq!(operator_status(true), "needs_operator");
        assert_eq!(operator_status(false), "fail");
        for (field, value) in [
            ("launches", json!(1)),
            ("activations", json!(1)),
            ("focus", json!(3)),
            ("state_changed", json!(true)),
        ] {
            let mut moved = quiet.clone();
            moved[field] = value;
            let movement = Movement::observed(&moved, false, false, false).unwrap();
            assert!(
                matches!(negative_verdict(&movement), Negative::Moved(_)),
                "{field}"
            );
            moved[field] = Value::Null;
            assert!(Movement::observed(&moved, false, false, false).is_err());
        }
        for (generations, capture, terminal) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let movement = Movement::observed(&quiet, generations, capture, terminal).unwrap();
            assert!(matches!(negative_verdict(&movement), Negative::Moved(_)));
        }
    }

    #[test]
    fn t_ghostty_qualify_verdict_needs_a_closed_interval() {
        // Mutations: judge the movement before the close check, or record
        // `needs_operator` or the positive control for an unclosed interval
        // or a missing count.
        let quiet = json!({"launches": 0, "activations": 0, "focus": 0, "state_changed": false});
        let still = Movement::observed(&quiet, false, false, false).unwrap();
        for positive in [false, true] {
            assert_eq!(
                case_verdict(false, positive, Some(&still)),
                Verdict::Unobservable
            );
            assert_eq!(case_verdict(true, positive, None), Verdict::Unobservable);
        }
        assert_eq!(Verdict::Unobservable.label(), "unobservable");
        assert_eq!(
            case_verdict(true, false, Some(&still)),
            Verdict::Negative(Negative::NeedsOperator)
        );
        assert_eq!(
            case_verdict(true, true, Some(&still)),
            Verdict::PositiveControl
        );
    }

    fn terminal(id: &str, title: &str, cwd: &str) -> Terminal {
        Terminal {
            id: id.to_owned(),
            title: title.to_owned(),
            cwd: cwd.to_owned(),
        }
    }

    /// The readiness check passes only both titles, once each, each in its
    /// directory as reported.
    #[test]
    fn t_ghostty_qualify_gate_requires_both_titles_in_their_directories() {
        let before = std::path::Path::new("/private/var/f/cwd-fixture/before");
        let tmp = std::path::Path::new("/tmp");
        let expected = [(TITLE_A, before), (TITLE_B, tmp)];
        let a_before = terminal("1", TITLE_A, "/private/var/f/cwd-fixture/before");
        let b_tmp = terminal("2", TITLE_B, "/tmp");
        assert_eq!(
            terminals_gap(&[a_before.clone(), b_tmp.clone()], expected),
            None
        );
        for terminals in [
            vec![
                terminal("1", TITLE_A, "/private/var/f/cwd-fixture/after"),
                b_tmp.clone(),
            ],
            // A link-equivalent spelling is not the path the case records.
            vec![
                terminal("1", TITLE_A, "/var/f/cwd-fixture/before"),
                b_tmp.clone(),
            ],
            vec![a_before.clone(), terminal("2", TITLE_A, "/tmp")],
            vec![a_before.clone()],
            vec![
                a_before.clone(),
                b_tmp.clone(),
                terminal("3", "other", "/tmp"),
            ],
        ] {
            assert!(terminals_gap(&terminals, expected).is_some());
        }
    }

    /// A gap asks again; only a state without a gap, `stop`, or an
    /// unrepairable state ends the step.
    #[test]
    fn t_ghostty_qualify_gate_asks_until_ready() {
        let (mut asked, mut notices) = (0, Vec::new());
        let mut gaps = vec![None, Some("rrx-118-b is not in /tmp".to_owned())];
        gate(
            || {
                asked += 1;
                // A gate that does not end on a ready state fails here.
                ensure!(asked <= 3, "gate did not end");
                Ok(())
            },
            || Ok(gaps.pop().unwrap()),
            |gap| {
                notices.push(gap.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!((asked, notices.len()), (2, 1));

        let mut checked = false;
        assert!(
            gate(
                || anyhow::bail!("stop"),
                || {
                    checked = true;
                    Ok(None)
                },
                |_| Ok(()),
            )
            .is_err()
        );
        assert!(!checked);
        assert!(gate(|| Ok(()), || anyhow::bail!("gone"), |_| Ok(())).is_err());
    }

    /// P-G5 measures only a new generation at a new pid, with the restored
    /// window; P-G6 reuse accepts only fresh windows.
    #[test]
    fn t_ghostty_qualify_relaunch_and_reuse_states() {
        let original = Generation {
            pid: 10,
            start_time: (1, 0),
            executable_path: "/Applications/Ghostty.app/Contents/MacOS/ghostty".into(),
            version: "1.4.0".to_owned(),
        };
        let at = |pid, start| Generation {
            pid,
            start_time: (start, 0),
            ..original.clone()
        };
        assert_eq!(relaunch(None, &original), Relaunch::Missing);
        assert_eq!(
            relaunch(Some(original.clone()), &original),
            Relaunch::Original
        );
        assert_eq!(relaunch(Some(at(10, 2)), &original), Relaunch::SamePid);
        assert_eq!(
            relaunch(Some(at(11, 2)), &original),
            Relaunch::New(at(11, 2))
        );

        // Only a new generation without a gap is measured; a same pid ends.
        let ready = relaunch_check(Relaunch::New(at(11, 2)), |_| None).unwrap();
        assert_eq!(ready, (None, Some(at(11, 2))));
        let gap = relaunch_check(Relaunch::New(at(11, 2)), |_| Some("gap".to_owned())).unwrap();
        assert_eq!(gap, (Some("gap".to_owned()), None));
        for waiting in [Relaunch::Missing, Relaunch::Original] {
            let (gap, found) = relaunch_check(waiting, |_| None).unwrap();
            assert!(gap.is_some() && found.is_none());
        }
        assert!(relaunch_check(Relaunch::SamePid, |_| None).is_err());

        assert!(is_replacement(&at(10, 2), &original));
        assert!(!is_replacement(&original, &original));
        assert!(!is_replacement(&at(11, 2), &original));

        let fresh = [
            terminal("n1", TITLE_A, "/home"),
            terminal("n2", TITLE_B, "/home"),
        ];
        let restored = [
            terminal("o1", TITLE_A, "/home"),
            terminal("o2", TITLE_B, "/home"),
        ];
        let half = [
            terminal("o1", TITLE_A, "/home"),
            terminal("n2", TITLE_B, "/home"),
        ];
        let untitled = [
            terminal("o1", TITLE_A, "/home"),
            terminal("o2", TITLE_A, "/home"),
        ];
        assert_eq!(relaunch_gap(&restored, &["o1", "o2"]), None);
        assert!(relaunch_gap(&half, &["o1", "o2"]).is_some());
        assert!(relaunch_gap(&untitled, &["o1", "o2"]).is_some());
        assert_eq!(reuse_gap(&fresh, &["o1", "o2"]), None);
        assert!(reuse_gap(&half, &["o1", "o2"]).is_some());
        let fresh_untitled = [
            terminal("n1", TITLE_A, "/home"),
            terminal("n2", TITLE_A, "/home"),
        ];
        assert!(reuse_gap(&fresh_untitled, &["o1", "o2"]).is_some());
    }

    #[test]
    fn t_ghostty_qualify_p_g7_requires_cwd_and_reclassification() {
        let project = ProjectId::new();
        let root = Path::new("/private/tmp/rrx-o.synthetic/cwd-fixture");
        let observation = |name: &str, worktree_id: &str| {
            let dir = root.join(name);
            let row = json!({
                "target_token": TargetToken([1; 32]),
                "working_directory": dir,
                "association": {
                    "project": {"value": project},
                    "worktree": {"value": dir},
                    "worktree_id": worktree_id,
                },
            });
            Pg7Observation::from_reply(&row, root)
        };
        let before = observation(P_G7_BEFORE, "1.2");
        let mut after = observation(P_G7_AFTER, "1.3");
        let record = |after: Option<&Pg7Observation>| p_g7_record(project, Some(&before), after);
        let passed = record(Some(&after));
        assert_eq!(passed["condition"], "P-G7");
        assert_eq!(passed["status"], "pass");
        assert_eq!(passed["before"]["project"], json!(project));
        assert_eq!(passed["after"]["worktree_id"], "1.3");

        after.cwd = Some(P_G7_BEFORE);
        let unchanged_cwd = record(Some(&after));
        assert_eq!(unchanged_cwd["status"], "fail");
        assert_eq!(unchanged_cwd["cwd_transition"], "fail");
        assert_eq!(unchanged_cwd["worktree_reclassification"], "observed");

        after.cwd = Some(P_G7_AFTER);
        after.project = None;
        // Mutation: pass on cwd alone.
        assert_eq!(record(Some(&after))["status"], "fail");

        after.project = Some(project);
        after.worktree_id = before.worktree_id.clone();
        // Mutation: pass without a classification change (the old ID remains).
        let unchanged_worktree = record(Some(&after));
        assert_eq!(unchanged_worktree["status"], "fail");
        assert_eq!(unchanged_worktree["cwd_transition"], "observed");
        assert_eq!(unchanged_worktree["worktree_reclassification"], "fail");
        assert_eq!(unchanged_worktree["after"]["worktree_id"], "1.2");

        after.worktree_id = Some("1.3".into());
        after.worktree = Some(P_G7_BEFORE);
        assert_eq!(record(Some(&after))["status"], "fail");

        after.worktree = Some(P_G7_AFTER);
        after.terminal = Some(TargetToken([2; 32]));
        let different_terminal = record(Some(&after));
        assert_eq!(different_terminal["same_terminal"], false);
        assert_eq!(different_terminal["status"], "fail");
        assert_eq!(record(None)["status"], "fail");
    }

    #[test]
    fn t_ghostty_qualify_p_g7_evidence_uses_fixture_names() {
        let root = Path::new("/Users/synthetic/cwd-fixture");
        let project = ProjectId::new();
        let row = json!({
            "working_directory": "/Users/synthetic/outside",
            "association": {
                "project": {"value": project},
                "worktree": {"value": root.join(P_G7_BEFORE)},
                "worktree_id": "/Users/synthetic/invalid-id",
            },
        });
        let observed = Pg7Observation::from_reply(&row, root);
        let record = p_g7_record(project, Some(&observed), None);
        assert_eq!(record["before"]["cwd"], "other");
        assert_eq!(record["before"]["worktree"], P_G7_BEFORE);
        assert!(record["before"]["worktree_id"].is_null());
        assert!(!record.to_string().contains("/Users/"));
    }
}
