//! Host-only acceptance fixture. The operator owns all admissions and grants.
use super::{FIXTURE_PIN_MARKER, TMUX, checked, command, digest, directory, emit, provenance, run};
use crate::{
    cli::endpoint::{self, Discovery},
    cockpit::{
        limits::*,
        local_socket::{self, Reply, Request},
    },
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use rustix::process::{Pid, Signal, getuid, kill_process};
use serde_json::{Value, json};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufRead},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpStream, UnixStream},
    signal::unix::{SignalKind, signal},
    sync::mpsc,
    time::{self, Instant},
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest},
};

const LIFETIME: Duration = Duration::from_secs(30 * 60);
const STARTUP: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);
const MARKER: &str = "RRX123-A";

#[tokio::test]
#[ignore = "scripts/test-outside.sh cockpit-accept on the host"]
async fn cockpit_accept() -> Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let dir = directory()?;
    let metadata = dir.symlink_metadata()?;
    ensure!(
        metadata.uid() == getuid().as_raw() && metadata.mode() & 0o7777 == 0o700,
        "outside-entry directory must be private"
    );
    let binary =
        PathBuf::from(std::env::var_os("RRX_ACCEPT_BINARY").context("missing release binary")?);
    ensure!(
        binary.is_absolute(),
        "expected absolute release binary path"
    );
    println!();
    release_check(&dir, &binary)?;

    let active = dir.join("accept-active");
    File::create_new(&active)?;
    let mut fixture = Fixture::new(&dir, &binary);
    let result = async {
        fixture.setup().await?;
        fixture.checklist();
        let input = operator_input();
        tokio::select! {
            result = fixture.operate(input) => result,
            _ = interrupt.recv() => Ok(()),
            _ = terminate.recv() => Ok(()),
            _ = time::sleep(LIFETIME) => {
                println!("Fixture reached its 30-minute timeout.");
                Ok(())
            }
        }
    }
    .await;
    let cleanup = fixture.cleanup().await;
    if cleanup.is_ok() {
        fs::remove_file(active)?;
    }
    fixture.record_pending();
    cleanup?;
    result?;
    ensure!(
        fixture.observation != Some(false) && fixture.isolation != Some(false),
        "an automated acceptance check failed"
    );
    Ok(())
}

fn release_check(dir: &Path, binary: &Path) -> Result<()> {
    let mut version = command(binary, dir);
    version.arg("--version");
    let version = String::from_utf8(checked(version, dir, 4096, STARTUP)?)?;
    provenance(dir, "accept", "rrx", binary, version.trim())?;
    let bytes = fs::read(binary)?;
    let marker = FIXTURE_PIN_MARKER.as_bytes();
    let absent = !bytes.windows(marker.len()).any(|window| window == marker);
    emit(json!({
        "condition": "B4", "part": "release_override", "status": if absent {"pass"} else {"fail"},
        "marker": FIXTURE_PIN_MARKER, "marker_absent": absent,
    }));
    ensure!(
        absent,
        "test-only version override marker found in release rrx"
    );
    Ok(())
}

/// A foreground child of the harness. Neither shutdown nor restart looks up a PID by name.
struct OwnedChild {
    child: Child,
    stdout: PathBuf,
    stderr: PathBuf,
}

impl OwnedChild {
    fn start(mut cmd: Command, dir: &Path, name: &str) -> Result<Self> {
        let stdout = dir.join(format!("{name}.out"));
        let stderr = dir.join(format!("{name}.err"));
        cmd.process_group(0)
            .stdout(File::create(&stdout)?)
            .stderr(File::create(&stderr)?);
        Ok(Self {
            child: rrx_spawn_hygiene::spawn_std(cmd)?,
            stdout,
            stderr,
        })
    }

    fn check_running(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            let stderr = fs::read_to_string(&self.stderr).unwrap_or_default();
            bail!(
                "{} exited ({status}): {}",
                self.stderr.display(),
                stderr.trim()
            );
        }
        Ok(())
    }

    async fn stop(&mut self, signal: Signal) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        let pid = Pid::from_raw(i32::try_from(self.child.id())?).context("invalid child PID")?;
        match kill_process(pid, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => {}
            Err(error) => return Err(error.into()),
        }
        let deadline = Instant::now() + STARTUP;
        loop {
            if self.child.try_wait()?.is_some() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                self.child.kill()?;
                self.child.wait()?;
                return Ok(());
            }
            time::sleep(POLL).await;
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct Fixture<'a> {
    dir: &'a Path,
    binary: &'a Path,
    state: PathBuf,
    name: String,
    socket: PathBuf,
    socket_id: Option<(u64, u64, Option<SystemTime>)>,
    rrxd: Option<OwnedChild>,
    tmux: Option<OwnedChild>,
    cockpit: Option<OwnedChild>,
    port: u16,
    pane_a: String,
    tmux_qualified: bool,
    observation: Option<bool>,
    isolation: Option<bool>,
}

fn socket_identity(metadata: &Metadata) -> (u64, u64, Option<SystemTime>) {
    // tmux updates the socket mode when a real client attaches.
    (metadata.dev(), metadata.ino(), metadata.created().ok())
}

impl<'a> Fixture<'a> {
    fn new(dir: &'a Path, binary: &'a Path) -> Self {
        Self {
            dir,
            binary,
            state: dir.join("r"),
            name: format!("rrx-accept-{}", uuid::Uuid::new_v4().simple()),
            socket: PathBuf::new(),
            socket_id: None,
            rrxd: None,
            tmux: None,
            cockpit: None,
            port: 0,
            pane_a: String::new(),
            tmux_qualified: false,
            observation: None,
            isolation: None,
        }
    }

    fn rrx(&self) -> Command {
        let mut cmd = command(self.binary, self.dir);
        cmd.arg("--state")
            .arg(&self.state)
            .env("GIT_CONFIG_NOSYSTEM", "1");
        cmd
    }

    async fn setup(&mut self) -> Result<()> {
        let mut version = command(Path::new(TMUX), self.dir);
        version.arg("-V");
        let version = String::from_utf8(checked(version, self.dir, 4096, STARTUP)?)?;
        // Normalised as the product does (admission.rs `client_version`): only
        // the final newline goes, so a pin matches here exactly when it does there.
        let version = version.strip_suffix('\n').unwrap_or(&version);
        provenance(self.dir, "accept", "tmux", Path::new(TMUX), version)?;

        let mut daemon = self.rrx();
        daemon.arg("serve");
        self.rrxd = Some(OwnedChild::start(daemon, self.dir, "rrxd")?);
        let deadline = Instant::now() + STARTUP;
        while !matches!(endpoint::discover(&self.state).await, Discovery::Valid(..)) {
            self.rrxd.as_mut().expect("started rrxd").check_running()?;
            ensure!(
                Instant::now() < deadline,
                "fixture rrxd did not publish an endpoint"
            );
            time::sleep(POLL).await;
        }
        for (repo, project) in [("a", "fixture-A"), ("b", "fixture-B")] {
            let path = self.dir.join(repo);
            fs::create_dir(&path)?;
            self.git(
                &path,
                &["init", "--quiet", "--initial-branch=main", "--template="],
            )?;
            let tree = self.git(&path, &["mktree"])?;
            let commit = self.git(
                &path,
                &[
                    "-c",
                    "user.name=rrx fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "commit-tree",
                    tree.trim(),
                    "-m",
                    project,
                ],
            )?;
            self.git(&path, &["update-ref", "refs/heads/main", commit.trim()])?;
            let mut add = self.rrx();
            add.args(["project", "add"])
                .arg(path)
                .args(["--name", project, "--base", "main"]);
            checked(add, self.dir, COCKPIT_LIST_BYTES, STARTUP)
                .with_context(|| format!("register {project} in fixture rrxd"))?;
        }
        self.socket = Path::new("/tmp")
            .canonicalize()?
            .join(format!("tmux-{}", getuid().as_raw()))
            .join(&self.name);
        self.start_tmux().await?;
        let server = String::from_utf8(self.tmux_cmd(&["display-message", "-p", "#{version}"])?)?;
        let server = server.strip_suffix('\n').unwrap_or(&server);
        self.tmux_qualified = TMUX_PROVEN_VERSIONS.iter().any(|pin| {
            pin.client == version
                && pin.server == server
                && pin.limits_digest == limits_digest(pin.restricted_input)
        });
        emit(json!({
            "condition": "product-path-versions", "tmux_client": version, "tmux_server": server,
            "tmux": if self.tmux_qualified {"qualified"} else {"unproven"},
            "limits_sha256": limits_digest(false), "restricted_limits_sha256": limits_digest(true),
            "ghostty_pins": GHOSTTY_PROVEN_VERSIONS.len(),
        }));
        self.start_cockpit().await?;
        self.check_unadmitted().await?;
        if !self.tmux_qualified {
            // An unproven client is refused before first contact, whatever
            // the list holds. A proven client with an unproven server is
            // refused only after the operator's `y` and first query.
            let client_proven = TMUX_PROVEN_VERSIONS.iter().any(|pin| {
                pin.client == version && pin.limits_digest == limits_digest(pin.restricted_input)
            });
            if client_proven {
                // The fixture server runs the client's own binary, so this pair
                // is not expected. The product's refusal (its reason depends on
                // the server's reply) follows the operator's `y` and is not
                // observed here, so stop rather than end with a PASS. The server
                // version is in the `product-path-versions` record above.
                emit(json!({
                    "condition": "unproven-tmux-refusal", "reason": "not_observed",
                    "status": "not_proven",
                }));
                bail!(
                    "the tmux client is proven but the fixture server is not; the product refusal is not observed by the fixture"
                );
            } else {
                let mut admit = self.rrx();
                admit.args(["cockpit", "admit", &self.name]);
                let reply = run(admit, self.dir, 4096, STARTUP)?;
                let refused = reply.status.and_then(|status| status.code()) == Some(1)
                    && String::from_utf8_lossy(&reply.stderr).contains("\"client_unsupported\"");
                emit(json!({
                    "condition": "unproven-tmux-refusal", "reason": "client_unsupported",
                    "status": if refused {"pass"} else {"fail"},
                }));
                ensure!(
                    refused,
                    "product CLI did not refuse an unproven tmux client"
                );
            }
        }
        #[allow(clippy::const_is_empty)]
        let no_ghostty_pins = GHOSTTY_PROVEN_VERSIONS.is_empty();
        if no_ghostty_pins {
            println!(
                "Ghostty has no proven versions. Product Discover refuses an unproven instance; the operator's Ghostty run is still required."
            );
        }
        Ok(())
    }

    fn git(&self, path: &Path, args: &[&str]) -> Result<String> {
        let mut git = command(Path::new("/usr/bin/git"), self.dir);
        git.current_dir(path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args);
        Ok(String::from_utf8(checked(git, self.dir, 4096, STARTUP)?)?)
    }

    fn tmux_cmd(&self, args: &[&str]) -> Result<Vec<u8>> {
        let metadata = self.socket.symlink_metadata()?;
        ensure!(
            self.socket_id == Some(socket_identity(&metadata)),
            "fixture socket identity changed"
        );
        let mut cmd = command(Path::new(TMUX), self.dir);
        cmd.args(["-N", "-L", &self.name]).args(args);
        checked(cmd, self.dir, COCKPIT_LIST_BYTES, TMUX_COMMAND_TIMEOUT)
            .with_context(|| format!("fixture tmux {}", args[0]))
    }

    async fn start_tmux(&mut self) -> Result<()> {
        ensure!(
            self.socket.as_os_str().len() < COCKPIT_SOCKET_PATH_BYTES,
            "tmux socket path too long"
        );
        ensure!(
            self.socket
                .symlink_metadata()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
            "fixture socket name is already in use"
        );
        let mut cmd = command(Path::new(TMUX), self.dir);
        // -D gives the harness an owned foreground child before a socket exists.
        cmd.args(["-L", &self.name, "-f", "/dev/null", "-D"]);
        self.tmux = Some(OwnedChild::start(cmd, self.dir, "tmux")?);
        let deadline = Instant::now() + STARTUP;
        loop {
            self.tmux.as_mut().expect("started tmux").check_running()?;
            match self.socket.symlink_metadata() {
                Ok(metadata) => {
                    ensure!(
                        metadata.file_type().is_socket()
                            && metadata.uid() == getuid().as_raw()
                            && metadata.nlink() == 1,
                        "unexpected fixture socket entry"
                    );
                    self.socket_id = Some(socket_identity(&metadata));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            ensure!(
                Instant::now() < deadline,
                "tmux did not bind its fixture socket"
            );
            time::sleep(POLL).await;
        }
        let repo_a = self.dir.join("a");
        let repo_b = self.dir.join("b");
        self.clear_ready("a")?;
        self.clear_ready("b")?;
        let pane = self.tmux_cmd(&[
            "new-session",
            "-d",
            "-s",
            "accept",
            "-n",
            "recorders",
            "-P",
            "-F",
            "#{pane_id}",
            "-c",
            repo_a.to_str().context("invalid repo path")?,
            &self.recorder("a"),
        ])?;
        self.pane_a = String::from_utf8(pane)?.trim().to_owned();
        ensure!(
            self.pane_a
                .strip_prefix('%')
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
            "invalid pane A identity"
        );
        self.tmux_cmd(&[
            "split-window",
            "-d",
            "-t",
            &self.pane_a,
            "-c",
            repo_b.to_str().context("invalid repo path")?,
            &self.recorder("b"),
        ])?;
        self.wait_recorder("a").await?;
        self.wait_recorder("b").await
    }

    fn recorder(&self, pane: &str) -> String {
        let path = |ext| shell_quote(&self.dir.join(format!("{pane}.{ext}")));
        format!(
            "stty raw -echo && : >> {bytes} && : > {ready} || exit 1; \
            printf 'fixture-{title}\\r\\n'; exec /usr/bin/tee -a {bytes}",
            bytes = path("bytes"),
            ready = path("ready"),
            title = pane.to_ascii_uppercase(),
        )
    }

    fn clear_ready(&self, pane: &str) -> Result<()> {
        match fs::remove_file(self.dir.join(format!("{pane}.ready"))) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    async fn wait_recorder(&self, pane: &str) -> Result<()> {
        let deadline = Instant::now() + STARTUP;
        while !self.dir.join(format!("{pane}.ready")).is_file() {
            ensure!(
                Instant::now() < deadline,
                "recorder {pane} did not become ready"
            );
            time::sleep(POLL).await;
        }
        Ok(())
    }

    async fn stop_tmux(&mut self) -> Result<()> {
        if let Some(mut child) = self.tmux.take() {
            child.stop(Signal::TERM).await?;
        }
        match self.socket.symlink_metadata() {
            Ok(metadata) if self.socket_id == Some(socket_identity(&metadata)) => {
                fs::remove_file(&self.socket)?;
            }
            Ok(_) if self.socket_id.is_some() => {
                bail!("fixture socket was replaced; retaining entry")
            }
            Ok(_) if !self.socket.as_os_str().is_empty() => {
                bail!("fixture socket ownership unconfirmed")
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.socket_id = None;
        Ok(())
    }

    async fn start_cockpit(&mut self) -> Result<()> {
        let mut cmd = self.rrx();
        cmd.args(["cockpit", "serve", "--port", &self.port.to_string()]);
        let mut child = OwnedChild::start(cmd, self.dir, "cockpit")?;
        let deadline = Instant::now() + STARTUP;
        let port = loop {
            child.check_running()?;
            if let Some(port) = fs::read_to_string(&child.stdout)?.lines().find_map(|line| {
                line.strip_prefix("http://127.0.0.1:")?
                    .strip_suffix('/')?
                    .parse::<u16>()
                    .ok()
            }) {
                ensure!(
                    port != 0 && (self.port == 0 || self.port == port),
                    "unexpected cockpit URL"
                );
                break port;
            }
            ensure!(
                Instant::now() < deadline,
                "cockpit did not print its canonical URL"
            );
            time::sleep(POLL).await;
        };
        self.port = port;
        println!(
            "Cockpit URL: http://127.0.0.1:{port}/ (use the printed open command to authenticate)"
        );
        self.cockpit = Some(child);
        Ok(())
    }

    async fn cleanup(&mut self) -> Result<()> {
        let cockpit = if let Some(mut cockpit) = self.cockpit.take() {
            cockpit.stop(Signal::INT).await
        } else {
            Ok(())
        };
        let tmux = if self.tmux.is_some() || self.socket_id.is_some() {
            self.stop_tmux().await
        } else {
            Ok(())
        };
        let rrxd = if let Some(mut rrxd) = self.rrxd.take() {
            rrxd.stop(Signal::TERM).await.and_then(|()| {
                let descriptor =
                    endpoint::execution_root(&self.state)?.join("control/endpoint.json");
                ensure!(
                    descriptor
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                    "rrxd did not retire its control endpoint descriptor"
                );
                Ok(())
            })
        } else {
            Ok(())
        };
        cockpit
            .and(tmux)
            .and(rrxd)
            .context("fixture cleanup incomplete")
    }

    fn checklist(&self) {
        let rrx = format!(
            "{} --state {} cockpit",
            shell_quote(self.binary),
            shell_quote(&self.state)
        );
        println!("Open:         {rrx} open");
        println!("Open input:   {rrx} open --allow-input");
        // An unproven client was already refused by the fixture itself.
        if self.tmux_qualified {
            println!("Admit:        {rrx} admit {}", self.name);
        }
        println!("Revoke all:   {rrx} revoke --all");
        println!("Bind:         {rrx} bind <candidate> --project fixture-A");
        println!(
            "Fixture tmux: env -u TMUX -u TMUX_TMPDIR '{TMUX}' -N -L {} attach -t accept",
            self.name,
        );
        println!("Fixture directory: {}", self.dir.display());
        println!(
            "Fixture controls (type in this terminal): observe, check-bytes, status, respawn-a, restart-server, restart-cockpit, quit"
        );
        let checklist = include_str!("../../../../../doc/verification/issue-123.md")
            .split_once("### Operator checklist\n")
            .expect("acceptance checklist heading")
            .1
            .split("\n### ")
            .next()
            .expect("acceptance checklist content");
        println!("{}", checklist.trim());
    }

    async fn operate(&mut self, mut input: mpsc::Receiver<String>) -> Result<()> {
        while let Some(line) = input.recv().await {
            if matches!(line.trim(), "observe" | "check-bytes") && !self.tmux_qualified {
                println!("The product path is unproven for this tmux client/server pair.");
                continue;
            }
            match line.trim() {
                "observe" => {
                    let result = self.observe().await;
                    self.observation = Some(result.is_ok());
                    emit(json!({
                        "condition": "P-T10", "part": "automated",
                        "status": if result.is_ok() {"pass"} else {"fail"},
                        "observe_interval_ms": COCKPIT_OBSERVE_INTERVAL.as_millis(),
                        "view_interval_ms": COCKPIT_VIEW_INTERVAL.as_millis(),
                        "hidden_view_interval_ms": COCKPIT_VIEW_HIDDEN_INTERVAL.as_millis(),
                    }));
                    if let Err(error) = result {
                        eprintln!("P-T10: {error:#}");
                    }
                }
                "check-bytes" => {
                    let a = fs::metadata(self.dir.join("a.bytes"))?.len();
                    let b = fs::metadata(self.dir.join("b.bytes"))?.len();
                    let passed = a == MARKER.len() as u64
                        && b == 0
                        && fs::read(self.dir.join("a.bytes"))? == MARKER.as_bytes();
                    self.isolation = Some(passed);
                    emit(json!({
                        "condition": "P-T11", "part": "recorder_bytes",
                        "status": if passed {"pass"} else {"fail"},
                        "marker": MARKER, "a_bytes": a, "b_bytes": b,
                    }));
                }
                "status" => {
                    let panes = self.tmux_cmd(&[
                        "list-panes",
                        "-a",
                        "-F",
                        "#{pane_id} #{pane_pid} #{pane_width}x#{pane_height}",
                    ])?;
                    print!(
                        "Fixture pane id, PID and size:\n{}",
                        String::from_utf8(panes)?
                    );
                    for pane in ["a", "b"] {
                        let path = self.dir.join(format!("{pane}.bytes"));
                        println!(
                            "{} bytes={} sha256={}",
                            pane,
                            fs::metadata(&path)?.len(),
                            digest(&path)?
                        );
                    }
                }
                "respawn-a" => {
                    self.clear_ready("a")?;
                    self.tmux_cmd(&[
                        "respawn-pane",
                        "-k",
                        "-t",
                        &self.pane_a,
                        "-c",
                        self.dir.join("a").to_str().context("invalid repo path")?,
                        &self.recorder("a"),
                    ])?;
                    self.wait_recorder("a").await?;
                }
                "restart-server" => {
                    self.stop_tmux().await?;
                    self.start_tmux().await?;
                    println!(
                        "Recreated fixture server {}. Check for expired admission before admitting again.",
                        self.name
                    );
                }
                "restart-cockpit" => {
                    if let Some(mut cockpit) = self.cockpit.take() {
                        cockpit.stop(Signal::KILL).await?;
                    }
                    self.start_cockpit().await?;
                    self.check_unadmitted().await?;
                }
                "quit" => return Ok(()),
                "" => {}
                _ => eprintln!(
                    "Expected observe, check-bytes, status, respawn-a, restart-server, restart-cockpit or quit."
                ),
            }
        }
        // With EOF there is still time to exercise the fixture from another terminal.
        std::future::pending().await
    }

    fn record_pending(&self) {
        for (condition, part, result) in [
            ("P-T10", "automated", self.observation),
            ("P-T11", "recorder_bytes", self.isolation),
        ] {
            if result.is_none() {
                emit(json!({"condition": condition, "part": part, "status": "not_proven"}));
            }
        }
    }

    async fn check_unadmitted(&self) -> Result<()> {
        let session = Probe::open(&self.state, self.port).await?;
        let result = async {
            let deadline = Instant::now() + COCKPIT_OBSERVE_INTERVAL * 3;
            loop {
                let page = session.post("/api/overview", &json!({})).await?;
                if let Some(rows) = page["terminals"].as_array()
                    && rows.iter().any(|row| {
                        row["kind"] == "tmux_server"
                            && row["server"] == self.name
                            && row["state"] == "not_admitted"
                    })
                {
                    // Stale paths may be listed as unconnectable. No other
                    // socket is contacted by this harness or admitted here.
                    ensure!(
                        rows.iter().all(|row| row["kind"] != "tmux_server"
                            || matches!(
                                row["state"].as_str(),
                                Some("not_admitted" | "unconnectable")
                            )),
                        "unexpected admission on a fresh cockpit"
                    );
                    emit(json!({"condition": "fixture-not-admitted", "status": "pass"}));
                    return Ok(());
                }
                ensure!(
                    Instant::now() < deadline,
                    "fixture socket missing from product overview"
                );
                time::sleep(COCKPIT_SWEEP_INTERVAL).await;
            }
        }
        .await;
        session.end().await?;
        result
    }

    async fn observe(&self) -> Result<()> {
        let session = Probe::open(&self.state, self.port).await?;
        let result = async {
            let (target, mut seen) = self.observed_pane(&session).await?;
            let baseline = self.observation_state()?;
            ensure!(baseline.iter().any(|line| line.starts_with("client ")),
                "attach a real client to fixture session accept first");
            self.tmux_cmd(&["set-option", "-t", "accept", "destroy-unattached", "on"])?;
            let result = async {
                let mut view = session.view(&target).await?;
                for hidden in [false, true] {
                    let interval = if hidden { COCKPIT_VIEW_HIDDEN_INTERVAL } else { COCKPIT_VIEW_INTERVAL };
                    view.send(Message::Text(json!({
                        "type": "visibility", "hidden": hidden,
                    }).to_string().into())).await?;
                    let mut frames = 0;
                    let mut samples = time::interval(COCKPIT_OBSERVE_INTERVAL);
                    let duration = (COCKPIT_OBSERVE_INTERVAL * 2).max(interval * 3);
                    let deadline = time::sleep(duration);
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            biased;
                            _ = &mut deadline => break,
                            _ = samples.tick() => {
                                ensure!(self.observation_state()? == baseline,
                                    "tmux attachment, clients or window size changed");
                            }
                            message = view.next() => {
                                let message = message.context("product view ended")??;
                                ensure!(!message.is_close(), "product view closed during observation");
                                if let Message::Text(text) = message {
                                    let value: Value = serde_json::from_str(text.as_str())?;
                                    match value["type"].as_str() {
                                        Some("frame") => frames += 1,
                                        Some("ready") => {}
                                        _ => bail!("product view refused or invalidated observation"),
                                    }
                                }
                            }
                        }
                    }
                    let (current_target, current_seen) = self.observed_pane(&session).await?;
                    ensure!(frames >= 2 && current_target == target && current_seen > seen,
                        "product overview or view did not refresh during measurement");
                    ensure!(self.observation_state()? == baseline,
                        "tmux attachment, clients or window size changed");
                    seen = current_seen;
                }
                Ok(())
            }.await;
            let restored = self.tmux_cmd(&["set-option", "-t", "accept", "destroy-unattached", "off"]);
            result.and(restored.map(|_| ()))
        }.await;
        session.end().await?;
        result
    }

    fn observation_state(&self) -> Result<Vec<String>> {
        let output = self.tmux_cmd(&[
            "list-sessions",
            "-F",
            "session #{session_id} #{session_attached}",
            ";",
            "list-clients",
            "-t",
            "accept",
            "-F",
            "client #{client_name} #{client_session} #{client_width} #{client_height}",
            ";",
            "list-windows",
            "-t",
            "accept",
            "-F",
            "window #{window_id} #{window_width} #{window_height}",
        ])?;
        let mut lines: Vec<_> = String::from_utf8(output)?
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort_unstable();
        ensure!(
            lines.iter().any(|line| line.starts_with("session "))
                && lines.iter().any(|line| line.starts_with("window ")),
            "fixture session or window missing"
        );
        Ok(lines)
    }

    async fn observed_pane(&self, session: &Probe) -> Result<(String, u64)> {
        let page = session.post("/api/overview", &json!({})).await?;
        let cwd = self.dir.join("a");
        let row = page["terminals"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| {
                row["kind"] == "terminal"
                    && row["server"] == self.name
                    && row["cwd"].as_str() == cwd.to_str()
            })
            .context("admit the fixture server and wait for pane A in the product overview")?;
        let target =
            hex(row["target_token"].as_str(), 64).context("pane A has no current target")?;
        let seen = row["observed_at_ms"]
            .as_u64()
            .context("pane A has no observation time")?;
        Ok((target.to_owned(), seen))
    }
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn operator_input() -> mpsc::Receiver<String> {
    let (send, receive) = mpsc::channel(8);
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(io::Result::ok) {
            if send.blocking_send(line).is_err() {
                break;
            }
        }
    });
    receive
}

/// A read-only synthetic session on the actual release cockpit. The build ID
/// comes from that child, since Cargo builds the harness in a different profile.
struct Probe {
    port: u16,
    build: String,
    token: String,
}

impl Probe {
    async fn open(state: &Path, port: u16) -> Result<Self> {
        let mut probe = Self {
            port,
            build: String::new(),
            token: String::new(),
        };
        let (headers, _) = probe.http("GET /", "").await?;
        let build = headers
            .lines()
            .find_map(|line| line.strip_prefix("x-rrx-build: "));
        probe.build = hex(build, 32)
            .context("product build header missing")?
            .to_owned();
        let path = state.with_file_name("r.cockpit").join("s");
        time::timeout(COCKPIT_HEADER_TIMEOUT, async {
            let stream = UnixStream::connect(path).await?;
            ensure!(
                stream.peer_cred()?.uid() == getuid().as_raw(),
                "foreign cockpit peer"
            );
            let mut peer = BufReader::new(stream);
            let hello: Value = local_socket::receive(&mut peer).await?;
            ensure!(
                hello["protocol"] == "cockpit-local.2" && hello["build_id"] == probe.build,
                "unexpected cockpit local hello"
            );
            local_socket::send(&mut peer, &Request::Open { allow_input: false }).await?;
            let Reply::Launch {
                port: launched,
                code,
            } = local_socket::receive(&mut peer).await?
            else {
                bail!("product cockpit refused the read-only probe");
            };
            ensure!(
                launched == port && hex(Some(&code), 64).is_some(),
                "invalid fixture launch response"
            );
            let exchange = probe.post("/api/session", &json!({"code": code})).await?;
            ensure!(
                exchange["input_eligible"] == false,
                "probe must be read-only"
            );
            probe.token = hex(exchange["token"].as_str(), 64)
                .context("invalid fixture token")?
                .to_owned();
            ensure!(
                matches!(
                    local_socket::receive(&mut peer).await?,
                    Reply::Exchanged { .. }
                ),
                "product did not confirm launch exchange"
            );
            Ok(probe)
        })
        .await?
    }

    async fn end(self) -> Result<()> {
        self.post("/api/session/end", &json!({})).await?;
        Ok(())
    }

    async fn post(&self, path: &str, value: &Value) -> Result<Value> {
        let body = value.to_string();
        let (_, response) = self.http(&format!("POST {path}"), &body).await?;
        serde_json::from_str(&response).context("invalid JSON from product cockpit")
    }

    async fn http(&self, request: &str, body: &str) -> Result<(String, String)> {
        let port = self.port;
        let auth = if self.token.is_empty() {
            String::new()
        } else {
            format!("Authorization: Bearer {}\r\n", self.token)
        };
        let request = format!(
            "{request} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
             Connection: close\r\nX-Rrx-Build: {}\r\n{auth}Content-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            self.build,
            body.len(),
        );
        time::timeout(COCKPIT_HEADER_TIMEOUT, async {
            let mut stream =
                TcpStream::connect(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await?;
            stream.write_all(request.as_bytes()).await?;
            let mut bytes = Vec::new();
            let max = COCKPIT_OVERVIEW_PAGE_BYTES + COCKPIT_HEADER_BYTES;
            stream.take(max as u64 + 1).read_to_end(&mut bytes).await?;
            ensure!(bytes.len() <= max, "oversized fixture HTTP reply");
            let response = String::from_utf8(bytes)?;
            let (headers, body) = response
                .split_once("\r\n\r\n")
                .context("invalid HTTP response")?;
            ensure!(
                headers.starts_with("HTTP/1.1 200 "),
                "fixture cockpit did not return HTTP 200"
            );
            Ok((headers.to_owned(), body.to_owned()))
        })
        .await?
    }

    async fn view(&self, target: &str) -> Result<WebSocketStream<TcpStream>> {
        let port = self.port;
        let mut request =
            format!("ws://127.0.0.1:{port}/ws/pane?target_token={target}").into_client_request()?;
        request
            .headers_mut()
            .insert("origin", format!("http://127.0.0.1:{port}").parse()?);
        request.headers_mut().insert(
            "sec-websocket-protocol",
            format!("rrx-cockpit.{}", self.build).parse()?,
        );
        time::timeout(COCKPIT_HEADER_TIMEOUT, async {
            let stream =
                TcpStream::connect(std::net::SocketAddr::from(([127, 0, 0, 1], port))).await?;
            let (mut ws, _) = client_async(request, stream).await?;
            ws.send(Message::Text(
                json!({"type": "auth", "token": self.token})
                    .to_string()
                    .into(),
            ))
            .await?;
            Ok(ws)
        })
        .await?
    }
}

fn hex(input: Option<&str>, length: usize) -> Option<&str> {
    input.filter(|s| s.len() == length && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
