use super::*;
use crate::cockpit::{
    limits::{COCKPIT_LIST_BYTES, TMUX_COMMAND_TIMEOUT, limits_digest},
    tmux::template::{GuardResult, Invocation, Nonce, PaneIdentity, ServerGeneration, Template},
};
use std::{
    collections::{HashMap, HashSet},
    os::unix::fs::FileTypeExt,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

// Reduce only this constant for an explicitly labelled P-T5 smoke run.
const STRESS_DELIVERIES_PER_COHORT: usize = 10_000;
const PANE_ID_LIFETIMES: usize = 10_000;
const PARTIAL_FAILURES_PER_CASE: usize = 1_000;
const FRAME_BYTES: usize = 16;
// Sent by the fixture (not the product) after the observed commands. It is
// one frame long and never matches a delivery frame.
const SENTINEL: &[u8; FRAME_BYTES] = b"RRXSENTINEL0000\n";

pub(in crate::cockpit) struct Server<'a> {
    pub(in crate::cockpit) dir: &'a Path,
    pub(in crate::cockpit) socket: String,
}

#[derive(Clone)]
pub(in crate::cockpit) struct Recorder {
    pub(in crate::cockpit) pane: PaneIdentity,
    tag: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ServerState {
    Running,
    Absent,
    Indeterminate,
}

/// A no-start client proves absence only by a completed non-zero exit with
/// tmux's own connection-failure line for this socket. A timeout, an output
/// limit, a signal or any other failure is no evidence that the server stopped.
fn server_state(status: Option<ExitStatus>, stderr: &[u8], socket: &str) -> ServerState {
    let Some(status) = status else {
        return ServerState::Indeterminate;
    };
    if status.success() {
        return ServerState::Running;
    }
    let refused = format!("no server running on {socket}\n");
    let missing = format!("error connecting to {socket} (No such file or directory)\n");
    if status.code().is_some_and(|code| code != 0)
        && (stderr == refused.as_bytes() || stderr == missing.as_bytes())
    {
        ServerState::Absent
    } else {
        ServerState::Indeterminate
    }
}

/// Remove the single drain sentinel. A missing or repeated sentinel means the
/// read cannot be attributed to a completed drain.
fn without_sentinel(data: &[u8]) -> Option<Vec<u8>> {
    without_sentinels(data, 1)
}

/// Remove exactly `count` drain sentinels (the sentinel cannot overlap
/// itself). Any other number means the read is not the drain it claims.
fn without_sentinels(data: &[u8], count: usize) -> Option<Vec<u8>> {
    let positions: Vec<usize> = data
        .windows(FRAME_BYTES)
        .enumerate()
        .filter(|(_, window)| *window == SENTINEL.as_slice())
        .map(|(position, _)| position)
        .collect();
    if positions.len() != count {
        return None;
    }
    let mut rest = Vec::with_capacity(data.len() - count * FRAME_BYTES);
    let mut start = 0;
    for position in positions {
        rest.extend_from_slice(&data[start..position]);
        start = position + FRAME_BYTES;
    }
    rest.extend_from_slice(&data[start..]);
    Some(rest)
}

/// Whole fixture names in a captured view. Splitting on every byte outside
/// the tag alphabet keeps `fixture-view-a` from matching `fixture-view-ab`.
fn shows_fixture(payload: &[u8], tag: &str) -> bool {
    let name = format!("fixture-{tag}");
    payload
        .split(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'-'))
        .any(|token| token == name.as_bytes())
}

/// The end of the escape sequence whose introducer follows the ESC at
/// `start - 1`, or `None` when the sequence cannot be removed. A CSI ends at
/// a final byte in 0x40..=0x7e, an OSC or other string sequence at BEL or
/// ST, and an ESC followed by a byte in 0x30..=0x7e is two bytes long. An
/// intermediate byte (as in `ESC ( B`), a sequence cut off by the end of the
/// payload, or a C0 control byte inside a CSI or string sequence other than
/// the BEL or ESC that ends it has no known end: CAN and SUB cancel the
/// sequence and a terminal shows the bytes after them, and other controls
/// are executed in the middle of the sequence.
fn escape_end(payload: &[u8], start: usize) -> Option<usize> {
    match *payload.get(start)? {
        b'[' => {
            let mut end = start + 1;
            while payload.get(end).is_some_and(|b| (0x20..=0x3f).contains(b)) {
                end += 1;
            }
            (0x40..=0x7e).contains(payload.get(end)?).then_some(end + 1)
        }
        b']' | b'P' | b'X' | b'^' | b'_' => {
            let mut end = start + 1;
            loop {
                match *payload.get(end)? {
                    0x07 => return Some(end + 1),
                    0x1b => return (payload.get(end + 1) == Some(&b'\\')).then_some(end + 2),
                    0x00..=0x06 | 0x08..=0x1a | 0x1c..=0x1f => return None,
                    _ => end += 1,
                }
            }
        }
        0x30..=0x7e => Some(start + 1),
        _ => None,
    }
}

/// `payload` with every terminal escape sequence replaced by `fill`, or
/// removed when `fill` is `None`. `None` when any escape cannot be removed
/// (see `escape_end`): such a view cannot be judged.
fn without_escapes(payload: &[u8], fill: Option<u8>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(payload.len());
    let mut index = 0;
    while index < payload.len() {
        if payload[index] != 0x1b {
            out.push(payload[index]);
            index += 1;
            continue;
        }
        index = escape_end(payload, index + 1)?;
        out.extend(fill);
    }
    Some(out)
}

/// A view isolated to `own`: every escape can be removed, its own fixture
/// name is a whole token once escapes become separators, and no other
/// fixture name occurs anywhere in the raw view or in the view with escapes
/// removed. Decoration next to or inside another name therefore cannot hide
/// it, and an escape the harness cannot parse fails the view.
fn view_isolated(payload: &[u8], own: &str, others: &[&str]) -> bool {
    let (Some(separated), Some(joined)) = (
        without_escapes(payload, Some(b' ')),
        without_escapes(payload, None),
    ) else {
        return false;
    };
    shows_fixture(&separated, own)
        && others.iter().all(|tag| {
            let name = format!("fixture-{tag}");
            [payload, joined.as_slice()].iter().all(|text| {
                !text
                    .windows(name.len())
                    .any(|window| window == name.as_bytes())
            })
        })
}

/// A drain read of a recorder that holds `sentinels` drain sentinels once
/// the latest one is written: `None` while fewer are in the file (an earlier
/// drain's sentinel at the end is not this one), the bytes without them once
/// exactly `sentinels` are there and the last one ends the file. More
/// sentinels, or bytes after the last one, mean the read is not that drain.
fn drain_state(data: &[u8], sentinels: usize) -> Result<Option<Vec<u8>>> {
    let count = data
        .windows(FRAME_BYTES)
        .filter(|window| *window == SENTINEL.as_slice())
        .count();
    if count < sentinels {
        return Ok(None);
    }
    ensure!(count == sentinels, "recorder repeated a drain sentinel");
    ensure!(
        data.ends_with(SENTINEL),
        "recorder holds bytes after the drain sentinel"
    );
    without_sentinels(data, sentinels)
        .context("recorder repeated or lost a drain sentinel")
        .map(Some)
}

/// A replaced recorder's file is complete only once its shell recorded that
/// `cat` ended with status 0, at EOF after writing every byte it read. No
/// record (the shell was killed) or another status (a read or write error)
/// leaves the trial unobservable.
fn recorder_finished(end: Option<&[u8]>) -> Result<()> {
    match end {
        Some(b"0") => Ok(()),
        Some(status) => anyhow::bail!(
            "unobservable: recorder ended with status {:?}",
            String::from_utf8_lossy(status)
        ),
        None => anyhow::bail!("unobservable: recorder left no end record"),
    }
}

/// A B1 trial's exit code. A trial cut off by the timeout or the output
/// limit, or ended by a signal, has none and is not a marker measurement.
fn trial_code(status: Option<ExitStatus>) -> Option<i32> {
    status.and_then(|status| status.code())
}

/// What a pane reads back for `synchronize-panes`: the window value, the
/// pane value (empty when unset) and the target's effective flags.
#[derive(Debug)]
struct SyncState {
    window: String,
    pane: String,
    flags: String,
}

/// A P-T2 configuration counts only if both scopes read back what was set
/// (an unset pane option reads empty) and the target's flags read `1:1`.
fn sync_configured(window: &str, pane: Option<&str>, read: &SyncState) -> bool {
    read.window == window && read.pane == pane.unwrap_or("") && read.flags == "1:1"
}

/// The no-fan-out supplement runs only when the target reads back its own
/// pane override off with flags `0:0`, while its sibling reads its pane
/// override on with flags `1:1`: only the sibling is synchronized.
fn sibling_only(target: &SyncState, sibling: &SyncState) -> bool {
    target.window == "on"
        && target.pane == "off"
        && target.flags == "0:0"
        && sibling.pane == "on"
        && sibling.flags == "1:1"
}

/// P-T2 passes only if the effective-only state (`0:1`) was produced and
/// refused with no byte to either pane. The no-fan-out supplement alone
/// leaves P-T2 unproven (design §18.3).
fn sync_verdict(effective_only: bool, bytes_as_expected: bool) -> Result<()> {
    ensure!(
        bytes_as_expected,
        "P-T2: bytes reached a pane outside the sync-off control"
    );
    ensure!(
        effective_only,
        "P-T2 not proven: this server cannot produce the effective-only state 0:1"
    );
    Ok(())
}

impl Server<'_> {
    pub(in crate::cockpit) fn fixture(&self, args: &[&str]) -> Result<Vec<u8>> {
        let reply = self.fixture_reply(args)?;
        ensure!(reply.success(), "fixture tmux command failed: {}", args[0]);
        Ok(reply.stdout)
    }

    /// A fixture command with its own bound: `false` only if it did not
    /// finish within it (the client is then killed and waited for); too
    /// much output or a failing exit is an error.
    pub(in crate::cockpit) fn fixture_within(
        &self,
        args: &[&str],
        bound: Duration,
    ) -> Result<bool> {
        let name = args.first().copied().unwrap_or_default();
        let mut cmd = command(Path::new(TMUX), self.dir);
        cmd.args(["-N", "-S", &self.socket]).args(args);
        let reply = run(cmd, self.dir, COCKPIT_LIST_BYTES, bound)?;
        ensure!(
            reply.stdout.len() <= COCKPIT_LIST_BYTES && reply.stderr.len() <= COCKPIT_LIST_BYTES,
            "fixture tmux command printed too much: {name}"
        );
        match reply.status {
            None => Ok(false),
            Some(status) => {
                ensure!(status.success(), "fixture tmux command failed: {name}");
                Ok(true)
            }
        }
    }

    /// `ps -o <field>= -p <pid>` for a fixture process, bounded: `None`
    /// when no process has the pid.
    pub(in crate::cockpit) fn process(&self, pid: &str, field: &str) -> Result<Option<String>> {
        ensure!(
            !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()),
            "invalid pid"
        );
        let mut ps = command(Path::new("/bin/ps"), self.dir);
        ps.args(["-o", &format!("{field}="), "-p", pid]);
        let reply = run(ps, self.dir, 4096, TMUX_COMMAND_TIMEOUT)?;
        let status = reply.status.context("ps did not finish")?;
        if status.success() {
            return Ok(Some(String::from_utf8(reply.stdout)?));
        }
        // `ps -p` exits 1 with no output when no process has the pid; any
        // other failure is not an observation of absence.
        ensure!(
            status.code() == Some(1) && reply.stdout.is_empty() && reply.stderr.is_empty(),
            "ps failed"
        );
        Ok(None)
    }

    fn fixture_reply(&self, args: &[&str]) -> Result<Reply> {
        let mut cmd = command(Path::new(TMUX), self.dir);
        cmd.args(["-N", "-S", &self.socket]).args(args);
        run(cmd, self.dir, COCKPIT_LIST_BYTES, TMUX_COMMAND_TIMEOUT)
    }

    fn invoke(&self, invocation: &Invocation) -> Result<Reply> {
        self.invoke_argv(invocation.argv(), invocation.stdout_limit)
    }

    /// Run a product argv, or a harness copy of one with an injected fault.
    fn invoke_argv(&self, argv: &[String], stdout_limit: usize) -> Result<Reply> {
        // Product argv must never redirect this harness to any other socket.
        ensure!(
            argv.get(0..3)
                .is_some_and(|head| head == ["-N", "-S", self.socket.as_str()]),
            "product argv escaped the fixture socket"
        );
        let mut cmd = command(Path::new(TMUX), self.dir);
        cmd.args(argv);
        run(cmd, self.dir, stdout_limit, TMUX_COMMAND_TIMEOUT)
    }

    fn state(&self) -> Result<ServerState> {
        let reply = self.fixture_reply(&["list-sessions"])?;
        Ok(server_state(reply.status, &reply.stderr, &self.socket))
    }

    fn generation(&self) -> Result<ServerGeneration> {
        let argv = Template::FirstContact(&self.socket)
            .build(&Nonce::random())
            .expect("canonical socket");
        let reply = self.invoke(&argv)?;
        ensure!(reply.success(), "first contact failed");
        ServerGeneration::parse(std::str::from_utf8(&reply.stdout)?, &self.socket)
            .map_err(|_| anyhow::anyhow!("invalid tmux generation or foreign socket"))
    }

    pub(in crate::cockpit) fn start(&self, tag: &str) -> Result<Recorder> {
        ensure!(
            !Path::new(&self.socket).exists(),
            "fixture socket already present"
        );
        let fixture = Self::recorder_command(tag);
        let mut cmd = command(Path::new(TMUX), self.dir);
        cmd.args([
            "-S",
            &self.socket,
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "qualification",
            "-P",
            "-F",
            "#{pane_id}",
            &fixture,
        ]);
        let id = checked(cmd, self.dir, COCKPIT_LIST_BYTES, TMUX_COMMAND_TIMEOUT)?;
        let id = std::str::from_utf8(&id)?.trim_end();
        // Keep the fixture window alive when the target is killed or respawned.
        self.recorder(id, tag)
    }

    pub(in crate::cockpit) fn kill(&self) -> Result<()> {
        // A server that already stopped leaves its socket and makes
        // kill-server fail, so only the absence probes below decide.
        if self.state()? != ServerState::Absent {
            self.fixture_reply(&["kill-server"])?;
        }
        // tmux 3.8 leaves the socket file after kill-server. Wait until a
        // no-start client reports no server, then remove the stale file from
        // this private fixture directory so the next start sees no socket.
        // Mutation: treat any list-sessions failure (a timeout) as stopped.
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        while self.state()? != ServerState::Absent {
            ensure!(Instant::now() < deadline, "fixture server did not stop");
            thread::sleep(Duration::from_millis(2));
        }
        match fs::symlink_metadata(&self.socket) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&self.socket)?,
            Ok(_) => anyhow::bail!("fixture socket path is not a socket"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn recorder_command(tag: &str) -> String {
        assert!(tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        // The paths are relative to the private fixture working directory.
        format!(
            // `stty` is /bin/stty on macOS and /usr/bin/stty on Linux; the
            // fixture PATH is fixed to /usr/bin:/bin, so the name resolves.
            // `cat` inherits the ignored HUP and TERM, so a killed or
            // respawned pane cannot stop it between reading bytes and
            // writing them; it ends at EOF once the pane's terminal closes.
            // The shell (the pane pid) waits for it and records its exit
            // status in `<tag>.end`, which `settled` requires to be 0.
            "trap '' HUP TERM; \
             stty raw -echo || exit 1; \
             printf 'fixture-{tag}\\r\\n'; \
             printf '%s' \"$$\" > {tag}.ready; /bin/cat >> {tag}.bytes; \
             printf '%s' \"$?\" > {tag}.end",
        )
    }

    pub(in crate::cockpit) fn split(&self, target: &str, tag: &str) -> Result<Recorder> {
        let fixture = Self::recorder_command(tag);
        let id = self.fixture(&[
            "split-window",
            "-d",
            "-t",
            target,
            "-P",
            "-F",
            "#{pane_id}",
            &fixture,
        ])?;
        self.recorder(std::str::from_utf8(&id)?.trim_end(), tag)
    }

    fn recorder(&self, id: &str, tag: &str) -> Result<Recorder> {
        let generation = self.generation()?;
        let fields = self.fixture(&[
            "display-message",
            "-p",
            "-t",
            id,
            "#{session_id}\t#{window_id}\t#{pane_id}\t#{pane_pid}",
        ])?;
        let fields: Vec<_> = std::str::from_utf8(&fields)?
            .trim_end_matches('\n')
            .split('\t')
            .collect();
        let [session_id, window_id, pane_id, pane_pid] = fields.as_slice() else {
            anyhow::bail!("fixture did not yield a pane identity");
        };
        ensure!(id == *pane_id && !id.is_empty(), "fixture target changed");
        let ready = self.dir.join(format!("{tag}.ready"));
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        while fs::read_to_string(&ready).ok().as_deref() != Some(*pane_pid)
            || !self.dir.join(format!("{tag}.bytes")).is_file()
        {
            ensure!(
                Instant::now() < deadline,
                "raw recorder did not become ready"
            );
            thread::sleep(Duration::from_millis(2));
        }
        Ok(Recorder {
            tag: tag.into(),
            pane: PaneIdentity {
                generation,
                session_id: (*session_id).into(),
                window_id: (*window_id).into(),
                pane_id: (*pane_id).into(),
                pane_pid: (*pane_pid).into(),
            },
        })
    }

    fn data(&self, tag: &str) -> Result<Vec<u8>> {
        let path = self.dir.join(format!("{tag}.bytes"));
        let maximum = (STRESS_DELIVERIES_PER_COHORT + 2) * FRAME_BYTES;
        let mut data = Vec::new();
        File::open(path)?
            .take(maximum as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= maximum, "recorder overflow");
        Ok(data)
    }

    fn send_sentinel(&self, recorder: &Recorder) -> Result<()> {
        let hex: Vec<String> = SENTINEL.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut args = vec!["send-keys", "-H", "-t", recorder.pane.pane_id.as_str()];
        args.extend(hex.iter().map(String::as_str));
        self.fixture(&args).map(drop)
    }

    /// Everything a live recorder wrote before a fixture sentinel sent after
    /// the observed commands. A pane receives its bytes in order, so once the
    /// sentinel is in the file every earlier byte for that pane is there too.
    /// Mutation: read after a fixed sleep instead of the sentinel.
    pub(in crate::cockpit) fn drained(&self, recorder: &Recorder) -> Result<Vec<u8>> {
        self.drained_nth(recorder, 1)
    }

    /// The same drain for a recorder drained before: wait until the file
    /// holds `sentinels` sentinels (see `drain_state`), so an earlier drain's
    /// sentinel at the end of the file does not stand in for this one.
    /// Mutation: return as soon as the file ends with a sentinel.
    fn drained_nth(&self, recorder: &Recorder, sentinels: usize) -> Result<Vec<u8>> {
        self.send_sentinel(recorder)?;
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        loop {
            if let Some(rest) = drain_state(&self.data(&recorder.tag)?, sentinels)? {
                return Ok(rest);
            }
            ensure!(
                Instant::now() < deadline,
                "recorder did not write the drain sentinel"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// A recorder's file once its process has exited with an end record of
    /// status 0 (see `recorder_finished`), so no write can follow the read
    /// and every byte `cat` read is in the file. Bytes left unread in a
    /// closed pane never reached the process.
    fn settled(&self, recorder: &Recorder) -> Result<Vec<u8>> {
        let pid = recorder
            .pane
            .pane_pid
            .parse::<i32>()
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .context("invalid recorder pid")?;
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        while rustix::process::test_kill_process(pid) != Err(rustix::io::Errno::SRCH) {
            ensure!(Instant::now() < deadline, "recorder process did not exit");
            thread::sleep(Duration::from_millis(2));
        }
        let end = match File::open(self.dir.join(format!("{}.end", recorder.tag))) {
            Ok(file) => {
                let mut status = Vec::new();
                file.take(16).read_to_end(&mut status)?;
                Some(status)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        // Mutation: accept a missing end record or a non-zero status.
        recorder_finished(end.as_deref())?;
        self.data(&recorder.tag)
    }
}

impl Drop for Server<'_> {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.socket).is_ok() {
            let _ = self.kill();
        }
    }
}

fn templates<'a>(
    socket: &'a str,
    pane: &'a PaneIdentity,
    bytes: &'a [u8],
) -> [(&'static str, Template<'a>); 6] {
    [
        ("first_contact", Template::FirstContact(socket)),
        ("list", Template::List(&pane.generation)),
        ("identity", Template::Identity(pane)),
        ("snapshot", Template::Snapshot(pane)),
        ("tail", Template::Tail(pane)),
        ("input", Template::Input(pane, bytes)),
    ]
}

#[test]
#[ignore = "real tmux server; run through scripts/test-outside.sh"]
fn cockpit_tmux_qualify() -> Result<()> {
    let dir = directory()?;
    let socket = dir.join("s");
    let socket = socket
        .to_str()
        .context("socket path is not UTF-8")?
        .to_owned();
    ensure!(
        socket.len() < 104
            && socket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b)),
        "socket path does not meet the product grammar and length"
    );
    ensure!(
        !Path::new(&socket).exists(),
        "fixture socket already present"
    );
    let server = Server { dir: &dir, socket };
    let mut version = command(Path::new(TMUX), &dir);
    version.arg("-V");
    let version = String::from_utf8(checked(version, &dir, 4096, TMUX_COMMAND_TIMEOUT)?)?;
    provenance(&dir, "tmux", "tmux", Path::new(TMUX), version.trim_end())?;
    fs::write(dir.join("tmux-owned"), b"")?;
    let target = server.start("initial")?;
    server.split(&target.pane.pane_id, "initial-sibling")?;
    emit(json!({
        "group": "tmux", "server_version": target.pane.generation.version,
        "unrestricted_limits_sha256": limits_digest(false), "restricted_limits_sha256": limits_digest(true),
        "deliveries_per_cohort": STRESS_DELIVERIES_PER_COHORT,
    }));

    // B1 can invalidate this measurement, but observing product markers is not
    // a behavioral gate and does not change the later conditions.
    let b1 = condition("B1", || measure_hooks(&server, &target));
    server.kill()?;
    let p1 = condition("P-T1", || absent_socket(&server, &target.pane));
    let p2 = condition("P-T2", || synchronize(&server));
    let p5 = condition("P-T5", || stress(&server));
    let view = condition("B2-view", || view_isolation(&server));
    emit(
        json!({"condition": "B2", "status": if p2.is_ok() && p5.is_ok() && view.is_ok() {"pass"} else {"fail"}}),
    );
    let p6 = condition("P-T6", || pane_ids(&server));
    let p13 = condition("P-T13-template", || partial_failure(&server));
    b1.and(p1).and(p2).and(p5).and(view).and(p6).and(p13)
}

fn absent_socket(server: &Server<'_>, pane: &PaneIdentity) -> Result<()> {
    for (name, template) in templates(&server.socket, pane, b"x") {
        let argv = template.build(&Nonce::random()).expect("observed identity");
        let reply = server.invoke(&argv)?;
        // Only a socket path that does not exist counts; any other lookup
        // error is no evidence. Mutation: accept a signal exit, a timeout,
        // any other failure or any socket lookup error.
        let socket_missing = matches!(
            fs::symlink_metadata(&server.socket),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        ensure!(
            server_state(reply.status, &reply.stderr, &server.socket) == ServerState::Absent
                && socket_missing,
            "{name}: absent socket did not return tmux's typed connection failure"
        );
        ensure!(
            argv.classify(reply.success(), &reply.stdout) == GuardResult::Unknown,
            "{name}: absent socket had a conclusive guard result"
        );
    }
    emit(json!({"condition": "P-T1", "templates": 6}));
    Ok(())
}

fn input(server: &Server<'_>, pane: &PaneIdentity, data: &[u8]) -> Result<GuardResult<'static>> {
    let argv = Template::Input(pane, data)
        .build(&Nonce::random())
        .expect("synthetic fixture input");
    let reply = server.invoke(&argv)?;
    let result = match argv.classify(reply.success(), &reply.stdout) {
        GuardResult::Proven(payload) => {
            ensure!(payload.is_empty(), "input returned unexpected payload");
            GuardResult::Proven(b"")
        }
        GuardResult::RefusedGeneration => GuardResult::RefusedGeneration,
        GuardResult::RefusedPane => GuardResult::RefusedPane,
        GuardResult::Unknown => GuardResult::Unknown,
    };
    Ok(result)
}

fn synchronize(server: &Server<'_>) -> Result<()> {
    let result = (|| {
        let target = server.start("sync")?;
        let sibling = server.split(&target.pane.pane_id, "sync-sibling")?;
        let id = target.pane.pane_id.as_str();
        let sibling_id = sibling.pane.pane_id.as_str();
        let text = |bytes: Vec<u8>| -> Result<String> {
            Ok(String::from_utf8(bytes)?.trim_end().to_owned())
        };
        // Each scope and the flags are read back on their own, so a
        // set-option that did not take effect cannot hide behind another.
        let read = |pane: &str| -> Result<SyncState> {
            Ok(SyncState {
                window: text(server.fixture(&[
                    "show-options",
                    "-w",
                    "-v",
                    "-t",
                    pane,
                    "synchronize-panes",
                ])?)?,
                pane: text(server.fixture(&[
                    "show-options",
                    "-p",
                    "-v",
                    "-t",
                    pane,
                    "synchronize-panes",
                ])?)?,
                flags: text(server.fixture(&[
                    "display-message",
                    "-p",
                    "-t",
                    pane,
                    "#{synchronize-panes}:#{pane_synchronized}",
                ])?)?,
            })
        };
        for (name, window, pane) in [
            ("window", "on", None),
            ("pane", "off", Some("on")),
            ("both", "on", Some("on")),
        ] {
            // Start every case from the same baseline (window off, pane
            // unset), so a setting carried over from the previous case
            // cannot stand in for one this case skipped.
            server.fixture(&["set-option", "-pu", "-t", id, "synchronize-panes"])?;
            server.fixture(&["set-option", "-w", "-t", id, "synchronize-panes", "off"])?;
            server.fixture(&["set-option", "-w", "-t", id, "synchronize-panes", window])?;
            if let Some(pane) = pane {
                server.fixture(&["set-option", "-p", "-t", id, "synchronize-panes", pane])?;
            }
            let observed = read(id)?;
            emit(json!({"condition": "P-T2", "configuration": name,
                "observed_window": observed.window, "observed_pane": observed.pane,
                "observed_flags": observed.flags}));
            // Mutation: skip this check, or skip the window or the pane
            // set-option in a case, so a configuration that did not take
            // effect would let its refusal count for P-T2.
            ensure!(
                sync_configured(window, pane, &observed),
                "{name}: settings did not read back with flags 1:1 ({observed:?})"
            );
            // Synchronization is an input term of the nested pane guard.
            ensure!(
                input(server, &target.pane, b"x")? == GuardResult::RefusedPane,
                "{name}: input not refused by the pane guard"
            );
        }
        // A pane-level override can make the option and effective sync state
        // differ. Set it explicitly and record what the real server exposes.
        server.fixture(&["set-option", "-w", "-t", id, "synchronize-panes", "on"])?;
        server.fixture(&["set-option", "-p", "-t", id, "synchronize-panes", "off"])?;
        server.fixture(&[
            "set-option",
            "-p",
            "-t",
            sibling_id,
            "synchronize-panes",
            "on",
        ])?;
        let observed = read(id)?;
        let observed_sibling = read(sibling_id)?;
        emit(
            json!({"condition": "P-T2", "configuration": "pane_synchronized",
            "observed_window": observed.window, "observed_pane": observed.pane,
            "observed_flags": observed.flags, "sibling_observed_pane": observed_sibling.pane,
            "sibling_observed_flags": observed_sibling.flags}),
        );
        let effective_only = observed.window == "on"
            && observed.pane == "off"
            && observed_sibling.pane == "on"
            && observed.flags == "0:1";
        // The supplement runs only when the target reads 0:0 while its
        // sibling alone reads synchronized. Mutation: run it in any non-0:1
        // state.
        let eligible = !effective_only && sibling_only(&observed, &observed_sibling);
        // Bytes the target must hold before the sync-off control below.
        let mut target_before_control: &[u8] = b"";
        let mut supplement = "not run: sibling-only state not read back";
        if effective_only {
            // Mutation: accept a proven input here.
            ensure!(
                input(server, &target.pane, b"y")? == GuardResult::RefusedPane,
                "effective sync did not refuse"
            );
        } else if eligible {
            // Supplement only, not P-T2 evidence: the server does not expose
            // an effective-only state (the target reads 0:0 while only its
            // sibling is synchronized). Input to the unsynchronized target
            // must reach the target and never the synchronized sibling; the
            // drained recorders below decide.
            supplement = match input(server, &target.pane, b"y")? {
                GuardResult::Proven(_) => {
                    target_before_control = b"y";
                    "proven"
                }
                GuardResult::RefusedGeneration => "refused_generation",
                GuardResult::RefusedPane => "refused",
                GuardResult::Unknown => "unknown",
            };
        }
        server.fixture(&["set-option", "-pu", "-t", id, "synchronize-panes"])?;
        server.fixture(&["set-option", "-pu", "-t", sibling_id, "synchronize-panes"])?;
        server.fixture(&["set-option", "-w", "-t", id, "synchronize-panes", "off"])?;
        ensure!(
            input(server, &target.pane, b"off")? == GuardResult::Proven(b""),
            "sync-off control did not prove"
        );
        // Every synchronization override is cleared, so the fixture sentinel
        // reaches only the pane it names. The reads are cumulative: a byte
        // from any refused configuration or the supplement shows up here.
        let target_bytes = server.drained(&target)?;
        let sibling_bytes = server.drained(&sibling)?;
        let bytes_as_expected =
            target_bytes == [target_before_control, b"off"].concat() && sibling_bytes.is_empty();
        emit(json!({
            "condition": "P-T2", "effective_only_produced": effective_only,
            "result": if effective_only {
                "measured"
            } else {
                "not_proven_effective_only_unavailable"
            },
            "supplement_unsynchronized_target_beside_synchronized_sibling": if effective_only {
                "not run"
            } else if !eligible || supplement != "proven" {
                supplement
            } else if bytes_as_expected {
                "target only"
            } else {
                "bytes outside the target"
            },
            "sync_off_control_target_only": bytes_as_expected,
        }));
        sync_verdict(effective_only, bytes_as_expected)
    })();
    let stop = server.kill();
    result.and(stop)
}

fn pane_ids(server: &Server<'_>) -> Result<()> {
    let result = (|| {
        let base = server.start("pane-ids")?;
        let mut ids = HashSet::from([base.pane.pane_id.clone()]);
        for _ in 0..PANE_ID_LIFETIMES {
            let id = server.fixture(&[
                "split-window",
                "-d",
                "-t",
                &base.pane.pane_id,
                "-P",
                "-F",
                "#{pane_id}",
                "/bin/sleep 60",
            ])?;
            let id = std::str::from_utf8(&id)?.trim_end().to_owned();
            ensure!(
                id.starts_with('%') && ids.insert(id.clone()),
                "pane ID reused or invalid"
            );
            server.fixture(&["kill-pane", "-t", &id])?;
        }
        emit(json!({"condition": "P-T6", "created_and_killed": PANE_ID_LIFETIMES}));
        Ok(())
    })();
    let stop = server.kill();
    result.and(stop)
}

const ALIASES: &[(&str, &str, &[&str])] = &[
    ("display-message", "display", &["-p", "control"]),
    ("if-shell", "if", &["-F", "0", "display -p unreachable"]),
    ("list-panes", "lsp", &["-F", "control"]),
    ("capture-pane", "capturep", &["-p"]),
    ("send-keys", "send", &["-H", "78"]),
];

fn hook_names(server: &Server<'_>) -> Result<Vec<String>> {
    let hooks = server.fixture(&["show-hooks", "-g"])?;
    let relevant = |name: &str| {
        name.starts_with("after-") || name.starts_with("client-") || name == "command-error"
    };
    let valid = |name: &str| {
        name.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let mut names: HashSet<String> = std::str::from_utf8(&hooks)?
        .lines()
        .filter_map(|line| {
            let name = line.split([' ', '[']).next()?;
            (relevant(name) && valid(name)).then(|| name.to_owned())
        })
        .collect();
    // An unset array can be omitted from show-hooks. Supplement its display
    // with candidate names from the exact binary already identified by hash.
    // A name enters the trap matrix only if this server recognizes the hook.
    let mut binary = Vec::new();
    const MAX_BINARY_BYTES: u64 = 32 * 1024 * 1024;
    File::open(TMUX)?
        .take(MAX_BINARY_BYTES + 1)
        .read_to_end(&mut binary)?;
    ensure!(
        binary.len() as u64 <= MAX_BINARY_BYTES,
        "B1 cannot enumerate hook names from this binary"
    );
    let candidates: HashSet<_> = binary
        .split(|byte| *byte == 0)
        .filter_map(|bytes| {
            let name = std::str::from_utf8(bytes).ok()?;
            (relevant(name) && valid(name) && name.len() < 64).then_some(name)
        })
        .collect();
    for candidate in candidates {
        if !names.contains(candidate)
            && server
                .fixture_reply(&["show-hooks", "-g", candidate])?
                .success()
        {
            names.insert(candidate.to_owned());
        }
    }
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_unstable();
    ensure!(
        names.iter().any(|n| n == "command-error")
            && names.iter().any(|n| n.starts_with("after-"))
            && names.iter().any(|n| n.starts_with("client-")),
        "B1 could not enumerate hook families"
    );
    Ok(names)
}

fn measure_hooks(server: &Server<'_>, target: &Recorder) -> Result<()> {
    let names = hook_names(server)?;

    let marker = |key: &str| format!("run-shell 'printf x >> {}/{key}'", server.dir.display());
    // Only an absent marker file reads as zero; any other error makes the
    // count unobservable instead of a zero measurement.
    let count = |key: &str| -> Result<u64> {
        match fs::metadata(server.dir.join(key)) {
            Ok(meta) => Ok(meta.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(anyhow::anyhow!("B1 marker {key} unobservable: {error}")),
        }
    };
    let pane = &target.pane.pane_id;
    let scope_args = |scope| match scope {
        "global" => vec!["-g"],
        "session" => vec!["-t", pane.as_str()],
        "window" => vec!["-w", "-t", pane.as_str()],
        "pane" => vec!["-p", "-t", pane.as_str()],
        _ => unreachable!(),
    };
    let hook_args = |scope, flag| {
        let mut args = vec!["set-hook"];
        args.extend(scope_args(scope));
        if let Some(flag) = flag {
            args.push(flag);
        }
        args
    };
    // The explicit, non-product fire command exercises every installed hook,
    // including client events that one-shot clients cannot naturally trigger.
    let scopes = ["global", "session", "window", "pane"];
    let install = |scope| -> Result<()> {
        for name in &names {
            let key = format!("hook-{scope}-{name}");
            let action = marker(&key);
            let mut args = hook_args(scope, None);
            args.extend([name.as_str(), action.as_str()]);
            server.fixture(&args)?;
        }
        Ok(())
    };
    let clear = |scope| -> Result<()> {
        for name in &names {
            let mut args = hook_args(scope, Some("-u"));
            args.push(name);
            server.fixture(&args)?;
        }
        Ok(())
    };
    let mut controls = 0;
    for scope in scopes {
        install(scope)?;
        for name in &names {
            let key = format!("hook-{scope}-{name}");
            let before = count(&key)?;
            let mut args = hook_args(scope, Some("-R"));
            args.push(name);
            server.fixture(&args)?;
            ensure!(
                count(&key)? > before,
                "B1 missing explicit hook control: {scope}/{name}"
            );
            controls += 1;
        }
        clear(scope)?;
    }
    let alias = |index: usize, name: &str, builtin: &str| -> Result<()> {
        let slot = format!("command-alias[{}]", 1000 + index);
        let key = format!("alias-{name}");
        let value = format!("{name}={} ; {builtin}", marker(&key));
        server.fixture(&["set-option", "-s", &slot, &value])?;
        Ok(())
    };
    for (index, &(name, builtin, args)) in ALIASES.iter().enumerate() {
        alias(index, name, builtin)?;
        let mut control = vec![name];
        control.extend(args);
        server.fixture(&control)?;
        ensure!(
            count(&format!("alias-{name}"))? > 0,
            "B1 missing alias control: {name}"
        );
        controls += 1;
    }
    emit(json!({"condition": "B1", "positive_controls": controls}));
    let measure = |scope: &str, keys: &[String]| -> Result<()> {
        for (name, template) in templates(&server.socket, &target.pane, b"x") {
            let mut before = Vec::with_capacity(keys.len());
            for key in keys {
                before.push(count(key)?);
            }
            let invocation = template.build(&Nonce::random()).expect("observed pane");
            let reply = server.invoke(&invocation)?;
            // A trial cut off by the timeout or the output limit, or ended
            // by a signal, is not a marker measurement; a completed non-zero
            // exit still is. Mutation: record such a trial as a measurement.
            let Some(code) = trial_code(reply.status) else {
                anyhow::bail!("B1 {scope}/{name}: trial has no exit code (aborted or signalled)");
            };
            let mut markers = serde_json::Map::new();
            for (key, before) in keys.iter().zip(before) {
                markers.insert(key.clone(), json!(count(key)?.saturating_sub(before)));
            }
            emit(json!({"condition": "B1", "scope": scope, "template": name,
                "markers": markers, "exit_success": code == 0, "exit_code": code}));
        }
        Ok(())
    };
    measure(
        "aliases",
        &ALIASES
            .iter()
            .map(|(name, _, _)| format!("alias-{name}"))
            .collect::<Vec<_>>(),
    )?;
    for scope in scopes {
        install(scope)?;
        measure(
            scope,
            &names
                .iter()
                .map(|name| format!("hook-{scope}-{name}"))
                .collect::<Vec<_>>(),
        )?;
        clear(scope)?;
    }

    // Toggle traps whose triggers are absent from the mutator's own commands,
    // so their deltas can be attributed to the product loop.
    ensure!(
        names.iter().any(|n| n == "after-list-panes"),
        "B1 missing concurrent hook"
    );
    let hook = marker("hook-global-after-list-panes");
    let stop = AtomicBool::new(false);
    thread::scope(|threads| {
        let mutator = threads.spawn(|| -> Result<usize> {
            let mut toggles = 0;
            while !stop.load(Ordering::Relaxed) {
                alias(2, "list-panes", "lsp")?;
                server.fixture(&["set-hook", "-g", "after-list-panes", &hook])?;
                server.fixture(&["set-option", "-su", "command-alias[1002]"])?;
                server.fixture(&["set-hook", "-gu", "after-list-panes"])?;
                toggles += 1;
            }
            Ok(toggles)
        });
        let result = (0..16).try_for_each(|_| {
            measure(
                "concurrent",
                &[
                    "hook-global-after-list-panes".into(),
                    "alias-list-panes".into(),
                ],
            )
        });
        stop.store(true, Ordering::Relaxed);
        let toggles = mutator.join().expect("B1 mutator panicked")?;
        ensure!(toggles > 0, "B1 mutator did not run");
        emit(json!({"condition": "B1", "concurrent_toggle_cycles": toggles}));
        result
    })
}

#[derive(Clone, Copy, Debug)]
enum Mutation {
    Respawn,
    KillPane,
    Restart,
    SyncWindow,
    SyncPane,
    CopyMode,
    InputOff,
}

impl Mutation {
    fn all() -> [Self; 7] {
        [
            Self::Respawn,
            Self::KillPane,
            Self::Restart,
            Self::SyncWindow,
            Self::SyncPane,
            Self::CopyMode,
            Self::InputOff,
        ]
    }
}

fn stress(server: &Server<'_>) -> Result<()> {
    let mut failed = false;
    for (index, mutation) in Mutation::all().into_iter().enumerate() {
        let result = stress_cohort(server, index, mutation);
        let stopped = server.kill();
        let result = result.and(stopped);
        emit(
            json!({"condition": "P-T5", "cohort": format!("{mutation:?}"),
            "status": if result.is_ok() {"pass"} else {"fail"},
            "error": result.as_ref().err().map(ToString::to_string)}),
        );
        failed |= result.is_err();
    }
    ensure!(!failed, "P-T5: one or more cohorts failed");
    Ok(())
}

fn stress_cohort(server: &Server<'_>, index: usize, mutation: Mutation) -> Result<()> {
    let target = server.start(&format!("c{index}-a0"))?;
    let sibling = server.split(&target.pane.pane_id, &format!("c{index}-b0"))?;
    let current = Mutex::new(target.clone());
    let blocked_epoch = Mutex::new(None);
    let stop = AtomicBool::new(false);
    let old = target.pane.clone();
    let mut expected = HashMap::new();
    let mut outcomes = [0usize; 4];
    let mut matching_offers = 0;
    let mut blocked_offers = 0;
    let mut bad_proofs = 0;
    let (delivered, history, live) = thread::scope(|threads| {
        let mutator = threads.spawn(|| -> Result<_> {
            let mut target = target;
            let mut sibling = sibling;
            let mut history = vec![target.clone(), sibling.clone()];
            let mut changes = 0;
            while !stop.load(Ordering::Relaxed) {
                changes += 1;
                let tag = format!("c{index}-a{changes}");
                let id = target.pane.pane_id.as_str();
                match mutation {
                    Mutation::Respawn => {
                        let fixture = Server::recorder_command(&tag);
                        server.fixture(&["respawn-pane", "-k", "-t", id, &fixture])?;
                        target = server.recorder(id, &tag)?;
                        history.push(target.clone());
                    }
                    Mutation::KillPane => {
                        server.fixture(&["kill-pane", "-t", id])?;
                        target = server.split(&sibling.pane.pane_id, &tag)?;
                        history.push(target.clone());
                    }
                    Mutation::Restart => {
                        server.kill()?;
                        target = server.start(&tag)?;
                        sibling =
                            server.split(&target.pane.pane_id, &format!("c{index}-b{changes}"))?;
                        history.extend([target.clone(), sibling.clone()]);
                    }
                    Mutation::SyncWindow | Mutation::SyncPane => {
                        let scope = if matches!(mutation, Mutation::SyncWindow) {
                            "-w"
                        } else {
                            "-p"
                        };
                        server.fixture(&[
                            "set-option",
                            scope,
                            "-t",
                            id,
                            "synchronize-panes",
                            "on",
                        ])?;
                        *blocked_epoch.lock().expect("blocked state") = Some(changes);
                        thread::sleep(Duration::from_millis(25));
                        *blocked_epoch.lock().expect("blocked state") = None;
                        server.fixture(&[
                            "set-option",
                            scope,
                            "-t",
                            id,
                            "synchronize-panes",
                            "off",
                        ])?;
                    }
                    Mutation::CopyMode => {
                        server.fixture(&["copy-mode", "-t", id])?;
                        *blocked_epoch.lock().expect("blocked state") = Some(changes);
                        thread::sleep(Duration::from_millis(25));
                        *blocked_epoch.lock().expect("blocked state") = None;
                        server.fixture(&["send-keys", "-X", "-t", id, "cancel"])?;
                    }
                    Mutation::InputOff => {
                        server.fixture(&["select-pane", "-d", "-t", id])?;
                        *blocked_epoch.lock().expect("blocked state") = Some(changes);
                        thread::sleep(Duration::from_millis(25));
                        *blocked_epoch.lock().expect("blocked state") = None;
                        server.fixture(&["select-pane", "-e", "-t", id])?;
                    }
                }
                *current.lock().expect("recorder mutex") = target.clone();
                thread::sleep(Duration::from_millis(25));
            }
            ensure!(changes > 0, "mutator did not run");
            Ok((changes, history, [target, sibling]))
        });
        let result = (0..STRESS_DELIVERIES_PER_COHORT).try_for_each(|sequence| {
            let recorder = current.lock().expect("recorder mutex").clone();
            let frame = format!("RRX{sequence:012x}\n");
            let (pane, receiver) = if sequence % 2 == 0 {
                matching_offers += 1;
                (recorder.pane, Some(recorder.tag))
            } else if matches!(
                mutation,
                Mutation::Respawn | Mutation::KillPane | Mutation::Restart
            ) && recorder.pane != old
            {
                (old.clone(), None)
            } else {
                let mut mismatch = recorder.pane;
                mismatch.pane_pid = "0".into();
                (mismatch, None)
            };
            let epoch = *blocked_epoch.lock().expect("blocked state");
            let outcome = input(server, &pane, frame.as_bytes())?;
            // A known-blocked interval covers the whole attempt only when
            // the same epoch brackets it on both sides.
            let blocked = epoch.is_some() && *blocked_epoch.lock().expect("blocked state") == epoch;
            blocked_offers += usize::from(blocked && receiver.is_some());
            outcomes[match outcome {
                GuardResult::Proven(_) => 0,
                GuardResult::RefusedPane => 1,
                GuardResult::Unknown => 2,
                GuardResult::RefusedGeneration => 3,
            }] += 1;
            if let Some(tag) = receiver.filter(|_| !blocked) {
                expected.insert(frame, tag);
            } else if outcome == GuardResult::Proven(b"") {
                bad_proofs += 1;
            }
            Ok(())
        });
        stop.store(true, Ordering::Relaxed);
        let mutation_result = mutator.join().expect("stress mutator panicked");
        result.and(mutation_result)
    })?;
    // Judge only complete files: a live recorder after its drain sentinel,
    // a replaced one after its process exited with an end record of status
    // 0. A late misrouted or repeated frame then lands before the read
    // instead of after it, and a recorder that failed makes the cohort fail.
    let mut matches = 0;
    let mut invalid = 0;
    for recorder in history {
        let data = if live.iter().any(|current| current.tag == recorder.tag) {
            server.drained(&recorder)?
        } else {
            server.settled(&recorder)?
        };
        for frame in data.chunks(FRAME_BYTES) {
            let receiver = std::str::from_utf8(frame)
                .ok()
                .and_then(|frame| expected.remove(frame));
            if receiver.as_ref() == Some(&recorder.tag) {
                matches += 1;
            } else {
                invalid += frame.len();
            }
        }
    }
    emit(
        json!({"condition": "P-T5", "cohort": format!("{mutation:?}"),
        "deliveries": STRESS_DELIVERIES_PER_COHORT, "mutations": delivered, "matching_offers": matching_offers,
        "blocked_current_offers": blocked_offers, "wrong_proofs": bad_proofs,
        "matching_arrivals": matches, "invalid_bytes": invalid, "proven": outcomes[0],
        "refused": outcomes[1] + outcomes[3], "refused_pane": outcomes[1],
        "refused_generation": outcomes[3], "unknown": outcomes[2]}),
    );
    ensure!(
        !matches!(
            mutation,
            Mutation::SyncWindow | Mutation::SyncPane | Mutation::CopyMode | Mutation::InputOff
        ) || blocked_offers > 0,
        "no current-identity attempt wholly inside a blocked interval"
    );
    ensure!(
        matches > 0 && invalid == 0 && bad_proofs == 0,
        "missing matching delivery, wrong bytes or invalid proof"
    );
    Ok(())
}

fn view_isolation(server: &Server<'_>) -> Result<()> {
    let result = (|| {
        let target = server.start("view-a")?;
        let sibling = server.split(&target.pane.pane_id, "view-b")?;
        let mut wrong = target.pane.clone();
        wrong.pane_id = sibling.pane.pane_id.clone();
        // `others` lists fixtures that must not appear in the matching view.
        let check = |matching: &Recorder, others: &[&str], stale: &PaneIdentity| -> Result<()> {
            // A stale identity of the same server fails only the nested pane
            // guard; one of an old generation fails the outer guard.
            // Mutation: move a pane term into the generation guard.
            let refusal = if stale.generation == matching.pane.generation {
                GuardResult::RefusedPane
            } else {
                GuardResult::RefusedGeneration
            };
            let nonce = Nonce::random();
            for (name, control, old) in [
                (
                    "snapshot",
                    Template::Snapshot(&matching.pane),
                    Template::Snapshot(stale),
                ),
                (
                    "tail",
                    Template::Tail(&matching.pane),
                    Template::Tail(stale),
                ),
            ] {
                let control = control.build(&nonce).expect("valid control");
                let reply = server.invoke(&control)?;
                let GuardResult::Proven(payload) = control.classify(reply.success(), &reply.stdout)
                else {
                    anyhow::bail!("{name}: matching view not proven");
                };
                // Snapshot views carry ANSI decoration (`capture-pane -e`).
                // Mutation: accept a view that also holds another pane's or
                // the old generation's fixture, decorated or not.
                ensure!(
                    view_isolated(payload, &matching.tag, others),
                    "{name}: matching view lacks its own fixture or holds another"
                );
                let old = old.build(&Nonce::random()).expect("valid stale identity");
                let reply = server.invoke(&old)?;
                ensure!(
                    old.classify(reply.success(), &reply.stdout) == refusal,
                    "{name}: stale view did not refuse with {refusal:?}"
                );
            }
            Ok(())
        };
        check(&target, &[sibling.tag.as_str()], &wrong)?;
        server.kill()?;
        let next = server.start("view-c")?;
        ensure!(
            next.pane.generation != target.pane.generation,
            "server generation did not change"
        );
        // Every pane field is current; only the generation is the old one,
        // so the refusal can come from the generation terms alone.
        // Mutation: drop the generation terms from the guard.
        let mut old_generation = next.pane.clone();
        old_generation.generation = target.pane.generation.clone();
        check(
            &next,
            &[target.tag.as_str(), sibling.tag.as_str()],
            &old_generation,
        )?;
        emit(
            json!({"condition": "B2-view", "matching_checks": 4, "stale_checks": 4,
            "stale_after_restart": "generation_only"}),
        );
        Ok(())
    })();
    let stop = server.kill();
    result.and(stop)
}

/// The live neighbour holds nothing but drain sentinels. Each check sends one
/// more sentinel, so every earlier byte for the anchor is in its file.
/// Mutation: skip this check, or read the anchor without a sentinel.
fn neighbour_clear(server: &Server<'_>, anchor: &Recorder, drains: &mut usize) -> Result<()> {
    *drains += 1;
    ensure!(
        server.drained_nth(anchor, *drains)?.is_empty(),
        "bytes reached the live neighbouring pane"
    );
    Ok(())
}

fn partial_failure(server: &Server<'_>) -> Result<()> {
    let result = (|| {
        let anchor = server.start("partial-anchor")?;
        let mut drains = 0;
        let target = server.split(&anchor.pane.pane_id, "partial")?;
        let fault = Template::Input(&target.pane, b"partial")
            .build(&Nonce::random())
            .expect("observed pane");
        // Fault injection stays in the harness copy of the argv. The product
        // parser still consumes the real exit and nonce lines from this queue.
        let (argv, begin) = pause_after_begin(&fault, "capture-pane -p -t %2147483647")?;
        let reply = server.invoke_argv(&argv, fault.stdout_limit)?;
        ensure!(
            reply.stdout.starts_with(begin.as_bytes()),
            "deliberate failure never reached TRUE"
        );
        ensure!(
            fault.classify(reply.success(), &reply.stdout) == GuardResult::Unknown,
            "a deliberately failing command produced a conclusive reply"
        );
        // The failing client exited, so its queue is finished: both drains
        // below see every byte it could have sent.
        ensure!(
            server.drained(&target)?.is_empty(),
            "bytes sent after the failing command"
        );
        neighbour_clear(server, &anchor, &mut drains)?;
        server.fixture(&["kill-pane", "-t", &target.pane.pane_id])?;
        let pane_loss = partial_interruption(server, &anchor, &mut drains, Interruption::Pane);
        let client_loss = partial_interruption(server, &anchor, &mut drains, Interruption::Client);
        emit(
            json!({"condition": "P-T13-template", "deliberate_failures": 1,
            "neighbour_checks": drains,
            "revocation": "not_run_product_path_required",
            "pane_loss_error": pane_loss.as_ref().err().map(ToString::to_string),
            "client_loss_error": client_loss.as_ref().err().map(ToString::to_string)}),
        );
        pane_loss.and(client_loss)
    })();
    let stop = server.kill();
    result.and(stop)
}

/// A copy of the product argv with `fault` inserted after the begin line, and
/// the begin line the client prints. The product invocation is unchanged.
fn pause_after_begin(invocation: &Invocation, fault: &str) -> Result<(Vec<String>, String)> {
    let mut argv = invocation.argv().to_vec();
    let branch_index = argv.len() - 2;
    let branch = &mut argv[branch_index];
    // The begin command opens the TRUE branch of the innermost guard: the
    // outer branch itself for the list, the nested pane guard's first brace
    // block for a pane template.
    let marker = invocation
        .test_markers()
        .context("missing nonce markers")?
        .begin
        .to_owned();
    let begin = format!("display-message -p \"{marker}\" ; ");
    ensure!(branch.matches(&begin).count() == 1, "missing begin command");
    let at = branch.find(&begin).context("missing begin command")? + begin.len();
    branch.insert_str(at, &format!("{fault} ; "));
    Ok((argv, format!("{marker}\n")))
}

#[derive(Clone, Copy, Debug)]
enum Interruption {
    Pane,
    Client,
}

fn partial_interruption(
    server: &Server<'_>,
    anchor: &Recorder,
    drains: &mut usize,
    interruption: Interruption,
) -> Result<()> {
    for attempt in 0..PARTIAL_FAILURES_PER_CASE {
        let tag = format!("partial-{interruption:?}-{attempt}");
        let target = server.split(&anchor.pane.pane_id, &tag)?;
        let channel = format!("rrx-{tag}");
        let invocation = Template::Input(&target.pane, b"partial")
            .build(&Nonce::random())
            .expect("observed pane");
        let (argv, begin) = pause_after_begin(
            &invocation,
            &format!("wait-for -L {channel} ; wait-for -U {channel}"),
        )?;
        server.fixture(&["wait-for", "-L", &channel])?;
        let mut cmd = command(Path::new(TMUX), server.dir);
        let mut file = tempfile::NamedTempFile::new_in(server.dir)?;
        cmd.args(&argv).stdout(file.reopen()?).stderr(Stdio::null());
        let mut child = rrx_spawn_hygiene::spawn_std(cmd)?;

        let stopped = (|| {
            let mut observed = Vec::new();
            let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
            while !observed.starts_with(begin.as_bytes()) {
                file.as_file_mut().take(4096).read_to_end(&mut observed)?;
                ensure!(
                    observed.len() < 4096
                        && Instant::now() < deadline
                        && child.try_wait()?.is_none(),
                    "not produced: client did not expose begin at the queue pause"
                );
                thread::sleep(Duration::from_millis(1));
            }
            match interruption {
                Interruption::Pane => server
                    .fixture(&["kill-pane", "-t", &target.pane.pane_id])
                    .map(drop),
                Interruption::Client => child.kill().map_err(Into::into),
            }
        })();
        // Always unlock and reap our child even when the interruption cannot
        // be produced. The isolated server may still execute a queued command.
        let unlock = server.fixture(&["wait-for", "-U", &channel]);
        let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
        let mut forced = false;
        let exit = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                forced = true;
                let _ = child.kill();
                break child.wait()?;
            }
            thread::sleep(Duration::from_millis(1));
        };
        stopped.and(unlock.map(drop))?;
        if let Interruption::Pane = interruption {
            // The resumed queue must fail the operation and the client must
            // exit by itself. Mutation: count the harness's deadline kill.
            ensure!(
                !forced && exit.code().is_some_and(|code| code != 0),
                "not produced: client did not exit on its own after pane loss"
            );
        }
        let mut reply = Vec::new();
        file.reopen()?
            .take(invocation.stdout_limit as u64 + 1)
            .read_to_end(&mut reply)?;
        // Capture what the caller could observe before killing the client. A
        // final nonce reaching a killed client would still have non-zero exit.
        ensure!(
            invocation.classify(exit.success(), &reply) == GuardResult::Unknown,
            "interrupted delivery was not unknown"
        );
        if let Interruption::Client = interruption {
            // The killed client's queue waited on the channel lock right
            // after begin. The harness's unlock hands the lock to that queue,
            // which keeps it until its own `wait-for -U`; the input is the
            // next command of the same queue pass. Taking the lock again
            // therefore succeeds only once the queue has passed its input,
            // or once tmux dropped the waiting command. A lock that is still
            // held when the fixture client times out leaves the attempt
            // unobservable. Only then is the target drained and closed, so
            // no queued command remains that could send it, or a
            // neighbour, a byte after the reads below.
            // Mutation: skip the re-lock and drain right after the unlock.
            server
                .fixture(&["wait-for", "-L", &channel])
                .context("unobservable: the interrupted queue did not release its lock")?;
            server.fixture(&["wait-for", "-U", &channel])?;
            // The queued delivery may have arrived once, before the sentinel.
            let drained = server.drained(&target)?;
            server.fixture(&["kill-pane", "-t", &target.pane.pane_id])?;
            let settled = without_sentinel(&server.settled(&target)?)
                .context("recorder repeated the drain sentinel")?;
            ensure!(
                settled == drained && (drained.is_empty() || drained == b"partial"),
                "unexpected bytes after client loss"
            );
        } else {
            ensure!(
                server.settled(&target)?.is_empty(),
                "bytes reached the killed pane"
            );
        }
        // The attempt's queue is finished in both cases (the client exited
        // by itself after pane loss, or the lock came back after client
        // loss) and the target's file is complete. The neighbour drained now
        // therefore holds every byte this attempt could send it.
        neighbour_clear(server, anchor, drains)?;
    }
    emit(
        json!({"condition": "P-T13-template", "interruption": format!("{interruption:?}"),
        "completed": PARTIAL_FAILURES_PER_CASE, "neighbour_checks": PARTIAL_FAILURES_PER_CASE}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

    const SOCKET: &str = "/private/tmp/rrx-o.test/s";

    #[test]
    fn t_tmux_qualify_server_absence() {
        // Mutations: treat any non-success (a timeout, a signal, another
        // failure line or another socket's line) as an absent server.
        let exit_1 = Some(ExitStatus::from_raw(1 << 8));
        let refused = format!("no server running on {SOCKET}\n");
        let missing = format!("error connecting to {SOCKET} (No such file or directory)\n");
        assert_eq!(
            server_state(exit_1, refused.as_bytes(), SOCKET),
            ServerState::Absent
        );
        assert_eq!(
            server_state(exit_1, missing.as_bytes(), SOCKET),
            ServerState::Absent
        );
        assert_eq!(
            server_state(Some(ExitStatus::from_raw(0)), b"", SOCKET),
            ServerState::Running
        );
        for (status, stderr) in [
            (None, refused.clone()),
            (Some(ExitStatus::from_raw(9)), refused.clone()),
            (exit_1, "server exited unexpectedly\n".to_owned()),
            (exit_1, format!("no server running on {SOCKET}x\n")),
            (exit_1, String::new()),
        ] {
            assert_eq!(
                server_state(status, stderr.as_bytes(), SOCKET),
                ServerState::Indeterminate,
                "{stderr:?}"
            );
        }
    }

    #[test]
    fn t_tmux_qualify_drain_sentinel() {
        // Mutation: accept a read with no sentinel or with a repeated one.
        let frame = b"RRX000000000001\n";
        assert_eq!(
            without_sentinel(&[frame.as_slice(), SENTINEL.as_slice()].concat()),
            Some(frame.to_vec())
        );
        assert_eq!(
            without_sentinel(&[SENTINEL.as_slice(), b"partial".as_slice()].concat()),
            Some(b"partial".to_vec())
        );
        assert_eq!(without_sentinel(frame), None);
        assert_eq!(
            without_sentinel(&[SENTINEL.as_slice(), SENTINEL.as_slice()].concat()),
            None
        );
    }

    #[test]
    fn t_tmux_qualify_repeated_drain() {
        // Mutation: accept a repeated drain whose sentinel count differs
        // from the drains sent, or keep a byte between two sentinels.
        let two = [SENTINEL.as_slice(), b"x".as_slice(), SENTINEL.as_slice()].concat();
        assert_eq!(without_sentinels(&two, 2), Some(b"x".to_vec()));
        assert_eq!(without_sentinels(&two, 1), None);
        assert_eq!(without_sentinels(&two, 3), None);
        assert_eq!(without_sentinels(b"", 0), Some(Vec::new()));
    }

    #[test]
    fn t_tmux_qualify_view_isolation() {
        // Mutations: tokenize the raw view (no escape handling), match
        // another fixture only as a whole token, ignore a name split by
        // decoration, or treat an escape the harness cannot parse (`ESC ( B`,
        // an unterminated sequence) as one byte or as the rest of the view,
        // or skip a C0 control byte (CAN cancels the OSC and shows the rest)
        // inside a string sequence or a CSI instead of failing the view.
        let own = b"\x1b[0m80\t24\n\x1b[31mfixture-view-a\x1b[0m\x1b7\r\n";
        assert!(view_isolated(own, "view-a", &["view-b"]));
        let leaks: [&[u8]; 11] = [
            b"fixture-view-a\r\nfix\x1b]0;title\x18ture-view-b\x07\r\n",
            b"fixture-view-a\r\nfix\x1b[1\x18ture-view-b\r\n",
            b"fixture-view-a\x1b[31mfixture-view-b\r\n",
            b"\x1b[31mfixture-view-a\x1b[31mfixture-view-b\x1b[0m\r\n",
            b"fixture-view-a\r\nfix\x1b[1mture-view-b\r\n",
            b"fixture-view-a\r\n\x1b]0;fixture-view-b\x07\r\n",
            b"fixture-view-a fixture-view-bc\r\n",
            b"fixture-view-a\r\nfix\x1b(Bture-view-b\r\n",
            b"fixture-view-a\r\n\x1b[31",
            b"fixture-view-a\r\n\x1b]0;title",
            b"fixture-view-a\r\n\x1b",
        ];
        for leaked in leaks {
            assert!(!view_isolated(leaked, "view-a", &["view-b"]), "{leaked:?}");
        }
        assert!(!view_isolated(b"fixture-view-ab\r\n", "view-a", &[]));
        assert!(!view_isolated(b"\x1b[31m\r\n", "view-a", &[]));
    }

    #[test]
    fn t_tmux_qualify_trial_code() {
        // Mutation: accept a signal exit or an aborted trial as a measurement.
        assert_eq!(trial_code(Some(ExitStatus::from_raw(0))), Some(0));
        assert_eq!(trial_code(Some(ExitStatus::from_raw(1 << 8))), Some(1));
        assert_eq!(trial_code(Some(ExitStatus::from_raw(9))), None);
        assert_eq!(trial_code(None), None);
    }

    #[test]
    fn t_tmux_qualify_sync_readback() {
        // Mutations: skip the window or the pane set-option in a case (its
        // scope then reads the baseline), trust the flags alone, or run the
        // supplement without the sibling-only state read back.
        let state = |window: &str, pane: &str, flags: &str| SyncState {
            window: window.into(),
            pane: pane.into(),
            flags: flags.into(),
        };
        assert!(sync_configured("on", None, &state("on", "", "1:1")));
        assert!(sync_configured(
            "off",
            Some("on"),
            &state("off", "on", "1:1")
        ));
        assert!(sync_configured("on", Some("on"), &state("on", "on", "1:1")));
        assert!(!sync_configured(
            "on",
            Some("on"),
            &state("off", "on", "1:1")
        ));
        assert!(!sync_configured("on", Some("on"), &state("on", "", "1:1")));
        assert!(!sync_configured("on", None, &state("on", "on", "1:1")));
        assert!(!sync_configured("on", None, &state("on", "", "0:1")));

        let target = state("on", "off", "0:0");
        let sibling = state("on", "on", "1:1");
        assert!(sibling_only(&target, &sibling));
        assert!(!sibling_only(&state("on", "off", "0:1"), &sibling));
        assert!(!sibling_only(&state("on", "", "0:0"), &sibling));
        assert!(!sibling_only(&target, &state("on", "", "1:1")));
        assert!(!sibling_only(&target, &state("on", "on", "0:0")));
    }

    #[test]
    fn t_tmux_qualify_recorder_end() {
        // Mutation: accept a missing end record or a non-zero status (in
        // `recorder_finished` or by skipping it in `settled`).
        assert!(recorder_finished(Some(b"0")).is_ok());
        for end in [
            None,
            Some(b"1".as_slice()),
            Some(b"".as_slice()),
            Some(b"0\n".as_slice()),
        ] {
            assert!(recorder_finished(end).is_err(), "{end:?}");
        }
    }

    #[test]
    fn t_tmux_qualify_drain_wait() {
        // Mutations: return as soon as the file ends with a sentinel, or
        // accept extra sentinels or bytes after the last one.
        let s = SENTINEL.as_slice();
        let x = b"x".as_slice();
        // The previous drain's sentinel ends the file: keep waiting.
        assert_eq!(drain_state(s, 2).unwrap(), None);
        assert_eq!(drain_state(&[s, x].concat(), 2).unwrap(), None);
        assert_eq!(drain_state(b"", 1).unwrap(), None);
        assert_eq!(
            drain_state(&[s, x, s].concat(), 2).unwrap(),
            Some(b"x".to_vec())
        );
        assert_eq!(drain_state(&[s, s].concat(), 2).unwrap(), Some(Vec::new()));
        assert!(drain_state(&[s, s, s].concat(), 2).is_err());
        assert!(drain_state(&[s, s, x].concat(), 2).is_err());
    }

    #[test]
    fn t_tmux_qualify_view_fixture_names() {
        // Mutation: match fixture names by substring.
        let view = b"\x1b[0m80\t24\nfixture-view-ab\r\n";
        assert!(shows_fixture(view, "view-ab"));
        assert!(!shows_fixture(view, "view-a"));
        assert!(!shows_fixture(b"fixture-view-a-old\n", "view-a"));
    }

    #[test]
    fn t_tmux_qualify_sync_verdict() {
        // Mutation: pass P-T2 on the no-fan-out supplement without 0:1.
        assert!(sync_verdict(true, true).is_ok());
        assert!(sync_verdict(false, true).is_err());
        assert!(sync_verdict(true, false).is_err());
    }
}
