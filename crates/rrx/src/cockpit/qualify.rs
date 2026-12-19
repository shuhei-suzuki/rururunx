//! Opt-in tests for the outside entry. No version becomes eligible here.

mod accept;
#[cfg(target_os = "macos")]
mod ghostty;
pub(super) mod tmux;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use super::tmux::TMUX;

pub(super) const FIXTURE_PIN_MARKER: &str = "rrx-tmux-adapter-test-only-pin-issue-120";

pub(super) fn emit(value: Value) {
    println!("RRX_QUALIFY {value}");
}

fn condition(name: &'static str, run: impl FnOnce() -> Result<()>) -> Result<()> {
    let result = run();
    emit(json!({"condition": name, "status": if result.is_ok() {"pass"} else {"fail"}}));
    result
}

pub(super) fn directory() -> Result<PathBuf> {
    let dir =
        PathBuf::from(std::env::var_os("RRX_QUALIFY_TEMP").context("use scripts/test-outside.sh")?);
    ensure!(
        dir.is_absolute() && dir.canonicalize()? == dir,
        "expected a canonical entry directory"
    );
    ensure!(
        dir.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("rrx-o.")),
        "expected the private outside-entry directory"
    );
    Ok(dir)
}

fn digest(file: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(file)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn provenance(
    dir: &Path,
    group: &str,
    name: &str,
    tool: &Path,
    version: &str,
) -> Result<()> {
    let commit = std::env::var("RRX_QUALIFY_COMMIT")?;
    ensure!(
        commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid source commit"
    );
    let mut harness = Sha256::new();
    let inputs: &[&[u8]] = match group {
        "accept" => &[
            include_bytes!("qualify/accept.rs"),
            include_bytes!("limits.rs"),
        ],
        "tmux" => &[
            include_bytes!("qualify/tmux.rs"),
            include_bytes!("tmux/template.rs"),
            include_bytes!("tmux/mod.rs"),
            include_bytes!("limits.rs"),
        ],
        "tmux-adapter" => &[
            include_bytes!("tmux/outside.rs"),
            include_bytes!("tmux/outside/p_t13.rs"),
            include_bytes!("server/outside.rs"),
            include_bytes!("server/authority.rs"),
            include_bytes!("server/auth.rs"),
            include_bytes!("server/mod.rs"),
            include_bytes!("qualify/tmux.rs"),
            include_bytes!("tmux/template.rs"),
            include_bytes!("tmux/mod.rs"),
            include_bytes!("tmux/spawn.rs"),
            include_bytes!("tmux/listing.rs"),
            include_bytes!("tmux/admission.rs"),
            include_bytes!("tmux/identity.rs"),
            include_bytes!("tmux/guard.rs"),
            include_bytes!("tmux/observe.rs"),
            include_bytes!("tmux/snapshot.rs"),
            include_bytes!("tmux/input.rs"),
            include_bytes!("sanitize.rs"),
            include_bytes!("limits.rs"),
        ],
        "ghostty" => &[
            include_bytes!("qualify/ghostty.rs"),
            include_bytes!("qualify/ghostty-observer.swift"),
            include_bytes!("ghostty/list.js"),
            include_bytes!("ghostty/focus.js"),
            include_bytes!("ghostty/scripts.rs"),
            include_bytes!("ghostty/process.rs"),
            include_bytes!("ghostty/adapter.rs"),
            include_bytes!("ghostty/consent.rs"),
            include_bytes!("projection.rs"),
            include_bytes!("assoc/mod.rs"),
            include_bytes!("assoc/matching.rs"),
            include_bytes!("assoc/state.rs"),
            include_bytes!("assoc/worktree.rs"),
            include_bytes!("binding.rs"),
            include_bytes!("limits.rs"),
            include_bytes!("tmux/spawn.rs"),
            include_bytes!("../../../rrx-process-tracker/src/macos/metadata.rs"),
            include_bytes!("../../../rrx-process-tracker/src/macos/automation.rs"),
        ],
        _ => unreachable!(),
    };
    for input in std::iter::once(include_bytes!("qualify.rs").as_slice())
        .chain(std::iter::once(
            include_bytes!("../../../../scripts/test-outside.sh").as_slice(),
        ))
        .chain(inputs.iter().copied())
    {
        harness.update((input.len() as u64).to_be_bytes());
        harness.update(input);
    }
    let mut uname = command(Path::new("/usr/bin/uname"), dir);
    uname.arg("-sr");
    let os = checked(uname, dir, 4096, Duration::from_secs(2))?;
    let mut date = command(Path::new("/bin/date"), dir);
    date.args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]);
    let utc = checked(date, dir, 4096, Duration::from_secs(2))?;
    emit(json!({
        "group": group, "tool": name, "version": version, "tool_sha256": digest(tool)?,
        "commit": commit, "harness_sha256": format!("{:x}", harness.finalize()),
        "os": String::from_utf8(os)?.trim(),
        "utc": String::from_utf8(utc)?.trim(),
    }));
    Ok(())
}

fn command(tool: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(tool);
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::null());
    cmd
}

struct Reply {
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Reply {
    fn success(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }
}

fn run(mut cmd: Command, dir: &Path, max: usize, timeout: Duration) -> Result<Reply> {
    let stdout = tempfile::tempfile_in(dir)?;
    let stderr = tempfile::tempfile_in(dir)?;
    cmd.stdout(stdout.try_clone()?).stderr(stderr.try_clone()?);
    let mut child = rrx_spawn_hygiene::spawn_std(cmd)?;
    let deadline = Instant::now() + timeout;
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Err(error) => break Err(error),
            Ok(None) => {}
        }
        let within_limit = |file: &File| file.metadata().is_ok_and(|m| m.len() <= max as u64);
        if Instant::now() >= deadline || !within_limit(&stdout) || !within_limit(&stderr) {
            break Ok(None);
        }
        thread::sleep(Duration::from_millis(1));
    };
    if !matches!(outcome, Ok(Some(_))) {
        let _ = child.kill();
        child.wait()?;
    }
    use std::io::{Seek, SeekFrom};
    let read = |mut file: File| -> Result<Vec<u8>> {
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let stdout = read(stdout)?;
    let stderr = read(stderr)?;
    Ok(Reply {
        status: outcome?.filter(|_| stdout.len() <= max && stderr.len() <= max),
        stdout,
        stderr,
    })
}

fn checked(cmd: Command, dir: &Path, max: usize, timeout: Duration) -> Result<Vec<u8>> {
    let reply = run(cmd, dir, max, timeout)?;
    ensure!(reply.success(), "fixture tool failed");
    Ok(reply.stdout)
}
