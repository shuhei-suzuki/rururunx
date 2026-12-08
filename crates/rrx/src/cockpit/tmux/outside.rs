//! Real-machine checks through the product adapter with fixture-only pins.
use super::{
    Adapter, Directory, ProvenVersion, TMUX, identity, limits_digest,
    spawn::{Client, Executable, Output, Request, Running, Spawner, System},
    template::{GuardResult, Nonce, PaneIdentity, ServerGeneration, Template},
};
use crate::cockpit::{
    limits::*,
    qualify::{self, tmux::Server},
    sanitize,
    server::{Outcome, Pane, Refusal, Screen},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
    os::unix::{
        fs::{MetadataExt, symlink},
        prelude::FileTypeExt,
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::{self, Instant};

const FIXTURE_PIN_MARKER: &str = "rrx-tmux-adapter-test-only-pin-issue-120";

#[derive(Default)]
struct MeasuredSpawner(AtomicUsize);

impl Spawner for MeasuredSpawner {
    fn executable(&self) -> io::Result<Option<Executable>> {
        System.executable()
    }

    fn spawn(&self, request: Request<'_>) -> io::Result<Box<dyn Client>> {
        if matches!(request, Request::Command(_)) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        System.spawn(request)
    }
}

struct Fixture<'a> {
    server: Server<'a>,
    spawner: Arc<MeasuredSpawner>,
    adapter: Arc<Adapter>,
    pane: Pane,
}

fn create_server(dir: &Path) -> Result<Server<'_>> {
    let socket = dir
        .join("s")
        .to_str()
        .context("fixture socket path is not UTF-8")?
        .to_owned();
    ensure!(
        socket.len() < COCKPIT_SOCKET_PATH_BYTES
            && socket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            && dir.symlink_metadata()?.mode() & 0o7777 == 0o700
            && dir.symlink_metadata()?.uid() == rustix::process::getuid().as_raw(),
        "fixture path must be short, canonical and private",
    );
    ensure!(
        fs::symlink_metadata(&socket).is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
        "fixture socket already present",
    );
    fs::write(dir.join("tmux-owned"), b"")?;
    Ok(Server { dir, socket })
}

async fn adapter(
    dir: &Path,
    spawner: Arc<MeasuredSpawner>,
    generation: &ServerGeneration,
    restricted: bool,
    condition: &str,
) -> Result<Arc<Adapter>> {
    let directory = Directory::fixture(dir);
    let versions = Adapter::new(directory.clone(), spawner.clone(), &[])
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let client = versions
        .client_version()
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let digest = limits_digest(restricted);
    qualify::provenance(dir, "tmux-adapter", "tmux", Path::new(TMUX), &client)?;
    qualify::emit(json!({
        "condition": condition, "marker": FIXTURE_PIN_MARKER, "client_version": client,
        "server_version": generation.version, "limits_sha256": digest,
        "restricted_input": restricted,
    }));
    let pin = ProvenVersion {
        client: Box::leak(client.into_boxed_str()),
        server: Box::leak(generation.version.clone().into_boxed_str()),
        restricted_input: restricted,
        limits_digest: Box::leak(digest.into_boxed_str()),
    };
    let adapter = Adapter::new(directory, spawner, Box::leak(Box::new([pin])))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let pending = adapter
        .prepare_admission("s")
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    adapter
        .confirm_admission(pending)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    adapter.refresh().await;
    Ok(adapter)
}

async fn fixture<'a>(
    dir: &'a Path,
    tag: &str,
    condition: &str,
) -> Result<(Fixture<'a>, PaneIdentity)> {
    let server = create_server(dir)?;
    let target = server.start(tag)?.pane;
    let spawner = Arc::new(MeasuredSpawner::default());
    let adapter = adapter(dir, spawner.clone(), &target.generation, false, condition).await?;
    let pane = handle(&adapter, &target)?;
    Ok((
        Fixture {
            server,
            spawner,
            adapter,
            pane,
        },
        target,
    ))
}

fn handle(adapter: &Adapter, target: &PaneIdentity) -> Result<Pane> {
    adapter
        .resolve_pane(identity::token(&adapter.key, target))
        .map_err(|e| anyhow::anyhow!("{e:?}"))
}

async fn deliver(adapter: &Arc<Adapter>, pane: Pane, bytes: &[u8]) -> Result<()> {
    let start = adapter
        .prepare_input(pane, bytes)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut child = start().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let outcome = child.wait().await;
    ensure!(
        outcome == Outcome::AcceptedByTmux,
        "delivery outcome: {outcome:?}"
    );
    Ok(())
}

async fn send_template(invocation: &super::template::Invocation) -> Result<Output> {
    let child = System.spawn(Request::Command(invocation))?;
    Running::new(child, |result| result)
        .wait()
        .await
        .context("client lost")?
        .map_err(|e| anyhow::anyhow!("client failed: {e:?}"))
}

#[tokio::test]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t4_socket_path_and_restart() -> Result<()> {
    let dir = qualify::directory()?;
    let (fixture, target) = fixture(&dir, "t4", "P-T4").await?;
    let socket = Path::new(&fixture.server.socket);
    let first = socket.symlink_metadata()?;
    let symlinked = dir.join("symlink");
    let hard = dir.join("hard");
    symlink(socket, &symlinked)?;
    fs::hard_link(socket, &hard)?;
    for alias in [&symlinked, &hard] {
        let path = alias.to_str().context("non-UTF8 fixture alias")?;
        let command = Template::FirstContact(path)
            .build(&Nonce::random())
            .map_err(|_| anyhow::anyhow!("bad alias"))?;
        let output = send_template(&command).await?;
        ensure!(output.success, "fixture alias could not connect");
        ensure!(
            ServerGeneration::parse(std::str::from_utf8(&output.stdout)?, &fixture.server.socket)
                .is_ok(),
            "server reported a path other than its bind path"
        );
        fs::remove_file(alias)?;
    }

    // Observe a stale pathname before the fixture helper removes it.
    let _ = fixture.server.fixture(&["kill-server"]);
    let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
    loop {
        fixture.adapter.refresh().await;
        let entries = fixture.adapter.overview();
        if entries.iter().all(|entry| entry["kind"] != "tmux_server")
            || entries
                .iter()
                .any(|entry| entry["state"] == "unconnectable")
        {
            if socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
            {
                ensure!(
                    entries
                        .iter()
                        .any(|entry| entry["state"] == "unconnectable"),
                    "stale socket was not identified"
                );
                qualify::emit(json!({"condition": "P-T4", "leftover_socket": "unconnectable"}));
            }
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "socket did not become unconnectable"
        );
        time::sleep(Duration::from_millis(10)).await;
    }
    fixture.server.kill()?;
    let replacement = fixture.server.start("t4-new")?;
    let second = socket.symlink_metadata()?;
    ensure!(
        (first.dev(), first.ino()) != (second.dev(), second.ino()),
        "socket inode reused"
    );
    ensure!(
        target.generation != replacement.pane.generation,
        "server generation unchanged"
    );
    let before = fixture.spawner.0.load(Ordering::SeqCst);
    ensure!(
        fixture.adapter.capture(fixture.pane).await.err() == Some(Refusal::TargetStale),
        "old pane resolved"
    );
    ensure!(
        fixture.spawner.0.load(Ordering::SeqCst) == before,
        "stale view spawned a client"
    );
    fixture.server.kill()?;
    qualify::emit(json!({"condition": "P-T4", "status": "pass"}));
    Ok(())
}

#[tokio::test]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t7_input_bytes_and_restricted_set() -> Result<()> {
    let dir = qualify::directory()?;
    let server = create_server(&dir)?;
    let target = server.start("t7-full")?;
    let restricted_target = server.split(&target.pane.pane_id, "t7-restricted")?;
    let spawner = Arc::new(MeasuredSpawner::default());
    let unrestricted = adapter(
        &dir,
        spawner.clone(),
        &target.pane.generation,
        false,
        "P-T7",
    )
    .await?;
    let all: Vec<_> = (u8::MIN..=u8::MAX).collect();
    let pane = handle(&unrestricted, &target.pane)?;
    let accepted = deliver(&unrestricted, pane, &all).await.is_ok();
    let actual = server.drained(&target)?;
    qualify::emit(json!({
        "condition": "P-T7", "status": if accepted && actual == all { "pass" } else { "fail" },
        "expected_bytes": all.len(), "received_bytes": actual.len(),
    }));

    let restricted = adapter(
        &dir,
        spawner.clone(),
        &target.pane.generation,
        true,
        "P-T7-restricted",
    )
    .await?;
    let pane = handle(&restricted, &restricted_target.pane)?;
    let before = spawner.0.load(Ordering::SeqCst);
    for byte in all
        .into_iter()
        .filter(|b| !TMUX_RESTRICTED_INPUT_BYTES.contains(b))
    {
        ensure!(
            restricted.prepare_input(pane, &[b'a', byte]).err()
                == Some(Refusal::InputBytesUnsupported),
            "restricted input did not refuse the frame"
        );
    }
    ensure!(
        spawner.0.load(Ordering::SeqCst) == before,
        "restricted byte reached spawn"
    );
    let allowed: Vec<_> = TMUX_RESTRICTED_INPUT_BYTES.collect();
    deliver(&restricted, pane, &allowed).await?;
    ensure!(
        server.drained(&restricted_target)? == allowed,
        "restricted recorder bytes differ"
    );
    server.kill()?;
    qualify::emit(json!({"condition": "P-T7-restricted", "status": "pass"}));
    Ok(())
}

fn write_screen(server: &Server<'_>, pane: &str, text: &[u8]) -> Result<()> {
    let tty = server.fixture(&["display-message", "-p", "-t", pane, "#{pane_tty}"])?;
    let tty = std::str::from_utf8(&tty)?.trim_end_matches('\n');
    let valid = tty
        .strip_prefix("/dev/ttys")
        .or_else(|| tty.strip_prefix("/dev/pts/"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    ensure!(valid, "fixture did not report a tty device");
    fs::OpenOptions::new()
        .write(true)
        .open(tty)?
        .write_all(text)?;
    Ok(())
}

async fn wait_screen(fixture: &Fixture<'_>, test: impl Fn(&Screen) -> bool) -> Result<Screen> {
    let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
    loop {
        let screen = fixture
            .adapter
            .capture(fixture.pane)
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?
            .screen;
        if test(&screen) {
            return Ok(screen);
        }
        ensure!(
            Instant::now() < deadline,
            "snapshot did not show the fixture state"
        );
        time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t8_snapshot_modes_size_and_markers() -> Result<()> {
    let dir = qualify::directory()?;
    let (fixture, target) = fixture(&dir, "t8", "P-T8").await?;
    let id = target.pane_id.as_str();
    let sibling = fixture.server.split(id, "t8-other")?;
    let normal = wait_screen(&fixture, |screen| {
        !screen.alternate_on
            && !screen.mode_on
            && screen.cells.contains("fixture-t8")
            && !screen.cells.contains("fixture-t8-other")
    })
    .await?;
    write_screen(
        &fixture.server,
        id,
        b"\x1b[?1049h\x1b[2J\x1b[Halternate-fixture",
    )?;
    wait_screen(&fixture, |screen| {
        screen.alternate_on && screen.cells.contains("alternate-fixture")
    })
    .await?;
    write_screen(&fixture.server, id, b"\x1b[?1049l")?;
    wait_screen(&fixture, |screen| {
        !screen.alternate_on && screen.cells.contains("fixture-t8")
    })
    .await?;

    fixture.server.fixture(&["copy-mode", "-t", id])?;
    let mode = wait_screen(&fixture, |screen| screen.mode_on).await?;
    let reference = fixture
        .server
        .fixture(&["capture-pane", "-p", "-e", "-M", "-t", id])?;
    ensure!(
        mode.cells == sanitize::screen(&reference),
        "copy-mode buffer differed"
    );
    fixture
        .server
        .fixture(&["send-keys", "-X", "-t", id, "cancel"])?;
    fixture
        .server
        .fixture(&["select-pane", "-t", &sibling.pane.pane_id])?;
    fixture
        .server
        .fixture(&["resize-pane", "-t", id, "-y", "7"])?;
    let resized = wait_screen(&fixture, |screen| !screen.mode_on && screen.height == 7).await?;
    let sibling_height = fixture.server.fixture(&[
        "display-message",
        "-p",
        "-t",
        &sibling.pane.pane_id,
        "#{pane_height}",
    ])?;
    ensure!(
        resized.height != normal.height
            && resized.height.to_string() != std::str::from_utf8(&sibling_height)?.trim_end(),
        "resize did not distinguish the non-active pane from its sibling",
    );

    let command = Template::Snapshot(&target)
        .build(&Nonce::random())
        .map_err(|_| anyhow::anyhow!("fixture identity invalid"))?;
    let markers = command
        .test_markers()
        .context("snapshot has nonce markers")?;
    let (begin, end) = (markers.begin, markers.end);
    for refused in [markers.refused_generation, markers.refused_pane] {
        write_screen(
            &fixture.server,
            id,
            format!("\x1b[2J\x1b[H{refused}\r\n").as_bytes(),
        )?;
        wait_screen(&fixture, |screen| {
            screen.cells.lines().any(|line| line == refused)
        })
        .await?;
        let output = send_template(&command).await?;
        ensure!(
            matches!(
                command.classify(output.success, &output.stdout),
                GuardResult::Proven(_)
            ),
            "pane output forged a refused result"
        );
    }
    write_screen(
        &fixture.server,
        id,
        format!("{begin}\r\n{end}\r\n").as_bytes(),
    )?;
    wait_screen(&fixture, |screen| {
        screen.cells.lines().any(|line| line == end)
    })
    .await?;
    let output = send_template(&command).await?;
    ensure!(
        output.success
            && output
                .stdout
                .split(|&b| b == b'\n')
                .filter(|line| *line == end.as_bytes())
                .count()
                >= 2,
        "duplicate marker was not produced by the fixture"
    );
    ensure!(
        command.classify(output.success, &output.stdout) == GuardResult::Unknown,
        "duplicated markers proved a frame"
    );
    fixture.server.kill()?;
    qualify::emit(json!({"condition": "P-T8-adapter", "status": "pass"}));
    // P-T8 also needs the same modes compared with a Ghostty client of the
    // same server. This harness has no such comparison, so the condition is
    // not proven and the test fails, as P-T2 does in the #118 harness: a
    // passing outside entry must not read as a qualified P-T8.
    // Mutation: return Ok here, or emit "pass" for P-T8-visual-required.
    qualify::emit(json!({
        "condition": "P-T8-visual-required", "status": "not proven",
        "entry": "cockpit-tmux-visual",
    }));
    anyhow::bail!("P-T8 not proven by this entry: run cockpit-tmux-visual at the same commit")
}

/// Ask on the controlling terminal until the answer is one of `accepted`.
/// End of input is an error, so a closed terminal cannot pass a step.
fn operator_answer(prompt: &str, accepted: &[&str]) -> Result<String> {
    use std::io::{BufRead, BufReader};
    let mut tty = fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    writeln!(tty, "rrx #120 — {prompt}")?;
    let mut reader = BufReader::new(tty.try_clone()?);
    loop {
        let mut answer = String::new();
        ensure!(
            reader.read_line(&mut answer)? > 0,
            "operator input ended; P-T8 stops"
        );
        let answer = answer.trim();
        if accepted.contains(&answer) {
            return Ok(answer.to_owned());
        }
        writeln!(
            tty,
            "rrx #120 — Not recognized. Type {}.",
            accepted.join(", ")
        )?;
    }
}

fn operator_ready(prompt: &str) -> Result<()> {
    let answer = operator_answer(prompt, &["ready", "stop"])?;
    ensure!(answer == "ready", "operator stopped P-T8");
    Ok(())
}

/// The attached clients, as `tty<TAB>termname<TAB>termtype<TAB>readonly<TAB>pid<TAB>created`;
/// the pid and creation time tell a re-attached client from the first.
fn attached_clients(server: &Server<'_>) -> Result<Vec<String>> {
    let listing = server.fixture(&[
        "list-clients",
        "-F",
        "#{client_tty}\t#{client_termname}\t#{client_termtype}\t#{client_readonly}\t#{client_pid}\t#{client_created}",
    ])?;
    Ok(std::str::from_utf8(&listing)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// A Ghostty reference client: exactly one client, read-only, whose terminal
/// type as reported by the terminal itself (XTVERSION) names Ghostty, so the
/// log carries its version; `TERM` alone is not enough. The error names what
/// is missing.
fn ghostty_client(clients: &[String]) -> std::result::Result<String, String> {
    let [client] = clients else {
        return Err(format!(
            "exactly one attached client is needed, found {}",
            clients.len()
        ));
    };
    let fields: Vec<&str> = client.split('\t').collect();
    let [tty, termname, termtype, readonly, pid, created] = fields[..] else {
        return Err("the client listing was not understood".to_owned());
    };
    if tty.is_empty() || pid.is_empty() || created.is_empty() {
        return Err("the client has no tty, pid or creation time to identify it".to_owned());
    }
    if readonly != "1" {
        return Err("the client is not read-only; attach with the printed command".to_owned());
    }
    let version = termtype
        .get(..8)
        .filter(|name| name.eq_ignore_ascii_case("ghostty "))
        .map(|_| termtype[8..].trim());
    if version.is_none_or(str::is_empty) {
        return Err(format!(
            "the client does not look like Ghostty (TERM {termname:?}, type {termtype:?})"
        ));
    }
    Ok(client.clone())
}

/// The reference is still attached and is the only client: the whole row,
/// so a client re-attached on the same tty (other pid or creation time) is
/// another client.
fn same_reference(clients: &[String], client: &str) -> bool {
    matches!(clients, [only] if only == client)
}

// Mutations: compare the tty only, or accept a second client.
#[test]
fn p_t8_re_attached_client_is_another_client() {
    let row = |pid: &str, created: &str| {
        format!("ttys9\txterm-ghostty\tghostty 1.4.0\t1\t{pid}\t{created}")
    };
    let reference = row("4242", "1765100000");
    assert!(same_reference(std::slice::from_ref(&reference), &reference));
    for other in [
        vec![row("4243", "1765100000")],
        vec![row("4242", "1765100001")],
        vec![reference.clone(), reference.clone()],
        vec![
            reference.clone(),
            row("4243", "1765100002").replace("ttys9", "ttys8"),
        ],
        vec![],
    ] {
        assert!(!same_reference(&other, &reference), "{other:?}");
    }
}

// Mutations: accept a second client, a writable client, a client that
// reports another terminal, `TERM=xterm-ghostty` without a reported type, a
// reported type without a version (or only spaces), a case-sensitive type
// match, or a client without an identity.
#[test]
fn p_t8_reference_is_one_read_only_ghostty_client() {
    let line = |term: &str, kind: &str, readonly: &str| {
        format!("ttys9\t{term}\t{kind}\t{readonly}\t4242\t1765100000")
    };
    for valid in [
        line("xterm-ghostty", "ghostty 1.4.0", "1"),
        line("xterm-256color", "ghostty 1.4.0", "1"),
        line("xterm-256color", "Ghostty 1.4.0", "1"),
    ] {
        assert_eq!(
            ghostty_client(std::slice::from_ref(&valid)),
            Ok(valid.clone())
        );
    }
    let ghostty = line("xterm-ghostty", "ghostty 1.4.0", "1");
    for invalid in [
        vec![],
        vec![ghostty.clone(), ghostty.clone()],
        vec![line("xterm-ghostty", "ghostty 1.4.0", "0")],
        vec![line("xterm-256color", "iTerm2 3.5.0", "1")],
        vec![line("xterm-256color", "", "1")],
        vec![line("xterm-ghostty", "", "1")],
        vec![line("xterm-ghostty", "iTerm2 3.5.0", "1")],
        vec![line("xterm-256color", "ghostty", "1")],
        vec![line("xterm-256color", "ghostty ", "1")],
        vec![line("xterm-256color", "ghostty   ", "1")],
        vec![line("xterm-256color", "ghosttyx 1.0", "1")],
        vec!["\txterm-ghostty\tghostty 1.4.0\t1\t4242\t1765100000".to_owned()],
        vec!["ttys9\txterm-ghostty\tghostty 1.4.0\t1\t\t1765100000".to_owned()],
        vec!["ttys9\txterm-ghostty\tghostty 1.4.0\t1\t4242\t".to_owned()],
        vec!["ttys9\txterm-ghostty".to_owned()],
    ] {
        assert!(ghostty_client(&invalid).is_err(), "{invalid:?}");
    }
}

/// Capture with a fresh observation; the operator's answers outlast the
/// observation TTL.
async fn fresh_screen(fixture: &Fixture<'_>, test: impl Fn(&Screen) -> bool) -> Result<Screen> {
    fixture.adapter.refresh().await;
    wait_screen(fixture, test).await
}

struct Shown<'s> {
    key: &'s str,
    mode: &'s str,
    // What the operator can find in that pane in this mode.
    hint: &'s str,
    // The tmux client puts the terminal cursor in the active pane only.
    cursor_compared: bool,
}

/// Show the product snapshot of one mode and ask whether the operator's
/// Ghostty client of the same server shows the same pane. The answer counts
/// only if the same client is attached before the frame and after the
/// fresh capture that follows the answer, and the pane is unchanged.
async fn compare_with_ghostty(
    fixture: &Fixture<'_>,
    client: &str,
    shown: Shown<'_>,
    screen: &Screen,
) -> Result<bool> {
    let Shown {
        key,
        mode,
        hint,
        cursor_compared,
    } = shown;
    ensure!(
        same_reference(&attached_clients(&fixture.server)?, client),
        "the reference client changed before the {mode} comparison"
    );
    let lines: Vec<&str> = screen.cells.lines().collect();
    let cursor = match screen.cursor {
        _ if !cursor_compared => "not compared (the pane is not active)".to_owned(),
        None => "hidden".to_owned(),
        Some([x, y]) => format!("column {x}, row {y}"),
    };
    let mut frame = format!(
        "P-T8 {mode}: the product snapshot of the pane that shows {hint}. \
         Size {}x{} (columns x rows), cursor {cursor}, \
         {} lines between the rulers; this terminal must be wider than {} columns:\n----\n",
        screen.width,
        screen.height,
        lines.len(),
        screen.width
    );
    for line in &lines {
        frame.push_str(line);
        frame.push('\n');
    }
    frame.push_str(&format!(
        "\x1b[0m----\nCompare that pane in the Ghostty window: text, colours, the edge marker, \
         the size{}. Type same if Ghostty shows the same, different if not, or stop.",
        if cursor_compared {
            " and the cursor"
        } else {
            ""
        }
    ));
    let answer = operator_answer(&frame, &["same", "different", "stop"])?;
    ensure!(answer != "stop", "operator stopped P-T8");
    let after = fresh_screen(fixture, |_| true).await?;
    ensure!(
        same_reference(&attached_clients(&fixture.server)?, client),
        "the reference client changed during the {mode} comparison"
    );
    ensure!(
        after.cells == screen.cells
            && (after.width, after.height, after.cursor)
                == (screen.width, screen.height, screen.cursor)
            && (after.alternate_on, after.mode_on) == (screen.alternate_on, screen.mode_on),
        "the pane changed during the {mode} comparison"
    );
    use sha2::Digest as _;
    let same = answer == "same";
    qualify::emit(json!({
        "condition": "P-T8-visual", "mode": key,
        "answer": if same { "same" } else { "different" },
        "width": screen.width, "height": screen.height, "cursor": screen.cursor,
        "cursor_compared": cursor_compared,
        "alternate_on": screen.alternate_on, "mode_on": screen.mode_on,
        "cells_sha256": format!("{:x}", sha2::Sha256::digest(screen.cells.as_bytes())),
    }));
    Ok(same)
}

/// Put a marker in the bottom-right cell, so a wrong width or height shows.
fn write_edge_marker(server: &Server<'_>, pane: &str, screen: &Screen, marker: char) -> Result<()> {
    write_screen(
        server,
        pane,
        format!("\x1b[{};{}H{marker}\x1b[H", screen.height, screen.width).as_bytes(),
    )
}

// P-T8 visual part: a read-only Ghostty client attached to the fixture
// server is the reference. The operator compares the product snapshot with
// it in the normal screen, the alternate screen, copy mode, and after
// resizing the pane while it is not active. P-T8 passes only with this
// record and `P-T8-adapter` at the same commit and digest.
// Mutation: emit pass when one mode is different.
#[tokio::test]
#[ignore = "isolated real tmux and an operator Ghostty client; use scripts/test-outside.sh cockpit-tmux-visual"]
async fn p_t8_ghostty_visual_comparison() -> Result<()> {
    let dir = qualify::directory()?;
    let (fixture, target) = fixture(&dir, "t8v", "P-T8-visual").await?;
    let id = target.pane_id.as_str();
    let sibling = fixture.server.split(id, "t8v-other")?;
    let session =
        fixture
            .server
            .fixture(&["display-message", "-p", "-t", id, "#{session_name}"])?;
    let session = std::str::from_utf8(&session)?.trim_end().to_owned();
    ensure!(
        !session.is_empty()
            && session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "fixture session name is not plain"
    );
    let mut prompt = format!(
        "Open a new Ghostty window and run\n  {TMUX} -N -S {} attach-session -f read-only -t {session}\n\
         Do not type into or resize that window afterwards. Type ready when it shows the \
         two fixture panes, or stop.",
        fixture.server.socket
    );
    let client = loop {
        operator_ready(&prompt)?;
        match ghostty_client(&attached_clients(&fixture.server)?) {
            Ok(client) => break client,
            Err(gap) => {
                prompt = format!("Not ready yet: {gap}. Type ready to look again, or stop.")
            }
        }
    };
    let fields: Vec<&str> = client.split('\t').collect();
    qualify::emit(json!({
        "condition": "P-T8-visual", "client_termname": fields[1], "client_termtype": fields[2],
    }));

    let mut results = Vec::new();
    let normal = fresh_screen(&fixture, |screen| {
        !screen.alternate_on
            && !screen.mode_on
            && screen.cells.contains("fixture-t8v")
            && !screen.cells.contains("fixture-t8v-other")
    })
    .await?;
    write_edge_marker(&fixture.server, id, &normal, '#')?;
    let normal = fresh_screen(&fixture, |screen| {
        !screen.alternate_on && screen.cells.contains('#')
    })
    .await?;
    let fixture_hint = "fixture-t8v (not fixture-t8v-other)";
    let shown = |key, mode, hint, cursor_compared| Shown {
        key,
        mode,
        hint,
        cursor_compared,
    };
    results.push(
        compare_with_ghostty(
            &fixture,
            &client,
            shown("normal", "normal screen", fixture_hint, true),
            &normal,
        )
        .await?,
    );

    write_screen(
        &fixture.server,
        id,
        b"\x1b[?1049h\x1b[2J\x1b[H\x1b[1;32malternate-fixture\x1b[0m",
    )?;
    let alternate = fresh_screen(&fixture, |screen| {
        screen.alternate_on && screen.cells.contains("alternate-fixture")
    })
    .await?;
    write_edge_marker(&fixture.server, id, &alternate, '@')?;
    let alternate = fresh_screen(&fixture, |screen| {
        screen.alternate_on && screen.cells.contains('@')
    })
    .await?;
    results.push(
        compare_with_ghostty(
            &fixture,
            &client,
            shown("alternate", "alternate screen", "alternate-fixture", true),
            &alternate,
        )
        .await?,
    );
    write_screen(&fixture.server, id, b"\x1b[?1049l")?;
    fresh_screen(&fixture, |screen| {
        !screen.alternate_on && screen.cells.contains("fixture-t8v")
    })
    .await?;

    fixture.server.fixture(&["copy-mode", "-t", id])?;
    let mode = fresh_screen(&fixture, |screen| screen.mode_on).await?;
    results.push(
        compare_with_ghostty(
            &fixture,
            &client,
            shown("copy_mode", "copy mode", fixture_hint, true),
            &mode,
        )
        .await?,
    );
    fixture
        .server
        .fixture(&["send-keys", "-X", "-t", id, "cancel"])?;

    fixture
        .server
        .fixture(&["select-pane", "-t", &sibling.pane.pane_id])?;
    let before = fixture
        .server
        .fixture(&["display-message", "-p", "-t", id, "#{pane_height}"])?;
    let before: u32 = std::str::from_utf8(&before)?.trim_end().parse()?;
    fixture
        .server
        .fixture(&["resize-pane", "-t", id, "-y", "7"])?;
    let resized = fresh_screen(&fixture, |screen| !screen.mode_on && screen.height == 7).await?;
    let sibling_height = fixture.server.fixture(&[
        "display-message",
        "-p",
        "-t",
        &sibling.pane.pane_id,
        "#{pane_height}",
    ])?;
    ensure!(
        resized.height < before
            && resized.height.to_string() != std::str::from_utf8(&sibling_height)?.trim_end(),
        "resize did not distinguish the non-active pane from its sibling",
    );
    write_edge_marker(&fixture.server, id, &resized, '%')?;
    let resized = fresh_screen(&fixture, |screen| {
        !screen.mode_on && screen.height == 7 && screen.cells.contains('%')
    })
    .await?;
    results.push(
        compare_with_ghostty(
            &fixture,
            &client,
            shown(
                "resized_inactive",
                "resized while not active",
                fixture_hint,
                false,
            ),
            &resized,
        )
        .await?,
    );

    fixture.server.kill()?;
    let all_same = results.iter().all(|same| *same);
    qualify::emit(json!({
        "condition": "P-T8-visual",
        "status": if all_same { "pass" } else { "fail" },
    }));
    ensure!(all_same, "a mode differed from the Ghostty client");
    Ok(())
}

#[tokio::test]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t9_maximum_frame() -> Result<()> {
    let dir = qualify::directory()?;
    let server = create_server(&dir)?;
    let target = server.start("t9")?;
    let spawner = Arc::new(MeasuredSpawner::default());
    for restricted in [false, true] {
        let adapter = adapter(
            &dir,
            spawner.clone(),
            &target.pane.generation,
            restricted,
            "P-T9",
        )
        .await?;
        let pane = handle(&adapter, &target.pane)?;
        let worst_case = json!({
            "type": "input", "grant_id": "ffffffff-ffff-ffff-ffff-ffffffffffff",
            "delivery_id": u64::MAX, "seen_frame_id": u64::MAX,
            "bytes": vec![if restricted { *TMUX_RESTRICTED_INPUT_BYTES.end() } else { u8::MAX }; COCKPIT_INPUT_FRAME_BYTES],
        });
        ensure!(
            serde_json::to_vec(&worst_case)?.len() <= COCKPIT_WS_MESSAGE_BYTES,
            "frame exceeds the client message limit"
        );
        deliver(
            &adapter,
            pane,
            &vec![if restricted { b'y' } else { b'x' }; COCKPIT_INPUT_FRAME_BYTES],
        )
        .await?;
    }
    let expected = [
        vec![b'x'; COCKPIT_INPUT_FRAME_BYTES],
        vec![b'y'; COCKPIT_INPUT_FRAME_BYTES],
    ]
    .concat();
    ensure!(
        server.drained(&target)? == expected,
        "maximal input frames differed from the recorder"
    );
    server.kill()?;
    qualify::emit(json!({"condition": "P-T9", "status": "pass"}));
    Ok(())
}

#[tokio::test]
#[ignore = "isolated real tmux; use scripts/test-outside.sh cockpit-tmux-adapter"]
async fn p_t14_last_output_time() -> Result<()> {
    let dir = qualify::directory()?;
    let (fixture, target) = fixture(&dir, "t14", "P-T14").await?;
    let admission = fixture
        .adapter
        .registry
        .live()
        .pop()
        .context("fixture not admitted")?;
    let read = || async {
        let rows = fixture
            .adapter
            .read_panes(&admission)
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok::<_, anyhow::Error>(
            rows.into_iter()
                .find(|row| row.identity == target)
                .context("fixture pane absent from PANEFMT")?
                .last_output,
        )
    };
    let before = read().await?;
    time::sleep(Duration::from_millis(1100)).await;
    write_screen(
        &fixture.server,
        &target.pane_id,
        b"\r\nlast-output-marker\r\n",
    )?;
    wait_screen(&fixture, |screen| {
        screen.cells.contains("last-output-marker")
    })
    .await?;
    let after = read().await?;
    let advanced = before
        .zip(after)
        .is_some_and(|(before, after)| after > before);
    qualify::emit(json!({
        "condition": "P-T14", "status": if advanced { "pass" } else { "not proven" },
        "advanced": advanced, "decimal_value_observed": before.is_some() || after.is_some(),
    }));
    fixture.server.kill()?;
    Ok(())
}
