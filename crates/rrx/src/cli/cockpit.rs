use crate::cockpit::{
    limits::{COCKPIT_VIEW_INTERVAL, LAUNCH_CODE_TTL},
    local_socket::{self, AdmissionAnswer, BindingAnswer, LocalSocket, Prompt, Reply, Request},
    projection::OverviewClient,
    server::{Listener, State},
    tmux::{self, Adapter},
};
use crate::domain::{BindingId, GoalId};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use std::{
    io::{self, BufRead, IsTerminal, Write},
    path::Path,
};
use tokio::{
    process,
    time::{self, Instant},
};

#[derive(Subcommand)]
pub enum Command {
    /// Run the cockpit in the foreground.
    Serve {
        /// A loopback TCP port (0 lets the OS choose).
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Open a new tab with a single-use launch code.
    Open {
        /// Let the tab request explicit input grants.
        #[arg(long)]
        allow_input: bool,
    },
    /// List current browser sessions.
    Sessions,
    /// End a browser session or all browser sessions.
    Revoke {
        #[arg(long, required_unless_present = "all", conflicts_with = "all", value_parser = parse_label)]
        session: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Admit the currently listed generation of a tmux server.
    Admit {
        #[arg(value_parser = parse_socket_name)]
        socket_name: String,
    },
    /// Revoke a tmux server admission and wait for its clients to stop.
    Unadmit {
        #[arg(value_parser = parse_socket_name)]
        socket_name: String,
    },
    /// Confirm a terminal's Project and optional Goal and Issue association.
    Bind {
        candidate: String,
        #[arg(long)]
        project: String,
        #[arg(long)]
        goal: Option<GoalId>,
        #[arg(long)]
        issue: Option<u64>,
    },
    /// Confirm clearing a terminal binding at the given version.
    Unbind {
        binding_id: BindingId,
        #[arg(long)]
        expected: u64,
    },
}

const ADMIT_WARNING: &str = concat!(
    "Admitting lets the cockpit send tmux commands to this server, including one unguarded first query. ",
    "Server hooks and command aliases can run and change what the guards, operations and replies mean ",
    "(make a guard pass or refuse, run another command, or print a reply that looks like the cockpit's). ",
    "The cockpit does not inspect or block hooks and aliases. ",
    "A same-UID process can replace the socket between the cockpit's check and its connection. ",
    "The B1 record for this version is in doc/verification/issue-118.md.\n",
);

fn confirm_admission(
    name: &str,
    mut input: impl BufRead,
    mut output: impl Write,
    stdin_is_terminal: bool,
    stderr_is_terminal: bool,
) -> io::Result<bool> {
    if !stdin_is_terminal || !stderr_is_terminal {
        return Err(io::Error::other("admit requires terminal stdin and stderr"));
    }
    write!(output, "{ADMIT_WARNING}Admit {name}? [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(answer.trim_end_matches(['\r', '\n']) == "y")
}

fn confirm_binding(
    prompt: &Prompt,
    mut input: impl BufRead,
    mut output: impl Write,
    stdin_is_terminal: bool,
    stderr_is_terminal: bool,
) -> io::Result<bool> {
    if !stdin_is_terminal || !stderr_is_terminal {
        return Err(io::Error::other(
            "binding confirmation requires terminal stdin and stderr",
        ));
    }
    if !prompt.has_safe_text() {
        return Err(io::Error::other("unsafe binding confirmation text"));
    }
    if Prompt::digest_of(&prompt.text) != prompt.digest {
        return Err(io::Error::other("invalid binding confirmation digest"));
    }
    write!(
        output,
        "{}SHA-256 {}\nConfirm binding change? [y/N] ",
        prompt.text, prompt.digest
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(answer.trim_end_matches(['\r', '\n']) == "y")
}

fn parse_socket_name(name: &str) -> Result<String, String> {
    tmux::valid_name(name)
        .then(|| name.to_owned())
        .ok_or_else(|| "expected a tmux socket name".to_owned())
}

fn parse_label(label: &str) -> Result<String, String> {
    if label.len() == 6 && is_lower_hex(label) {
        Ok(label.to_owned())
    } else {
        Err("expected a six-character session label".into())
    }
}

fn is_lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub async fn run(state: &Path, command: Command) -> Result<()> {
    let request = match command {
        Command::Serve { port } => return serve(state, port).await,
        Command::Open { allow_input } => Request::Open { allow_input },
        Command::Sessions => Request::Sessions,
        Command::Admit { socket_name } => Request::Admit { name: socket_name },
        Command::Unadmit { socket_name } => Request::Unadmit { name: socket_name },
        Command::Bind {
            candidate,
            project,
            goal,
            issue,
        } => Request::Bind {
            candidate,
            selector: project,
            goal,
            issue,
        },
        Command::Unbind {
            binding_id,
            expected,
        } => Request::Unbind {
            id: binding_id,
            expected,
        },
        Command::Revoke { session, all } => {
            ensure!(session.is_some() != all, "select one session or --all");
            Request::Revoke { session }
        }
    };
    let mut peer = local_socket::connect(state, &request).await?;
    if matches!(request, Request::Bind { .. } | Request::Unbind { .. }) {
        let prompt = match local_socket::receive_binding(&mut peer).await? {
            Reply::ConfirmBinding { prompt } => prompt,
            reply => return binding_reply(reply),
        };
        let stdin = io::stdin();
        let stderr = io::stderr();
        ensure!(
            confirm_binding(
                &prompt,
                stdin.lock(),
                stderr.lock(),
                stdin.is_terminal(),
                stderr.is_terminal()
            )?,
            "binding change declined"
        );
        local_socket::send(
            &mut peer,
            &BindingAnswer {
                digest: prompt.digest,
            },
        )
        .await?;
        return binding_reply(local_socket::receive_binding(&mut peer).await?);
    }
    match (request, local_socket::receive(&mut peer).await?) {
        (Request::Open { .. }, Reply::Launch { port, code }) => {
            ensure!(
                port != 0 && code.len() == 64 && is_lower_hex(&code),
                "invalid cockpit launch response"
            );
            let deadline = Instant::now() + LAUNCH_CODE_TTL;
            let url = format!("http://127.0.0.1:{port}/#{code}");
            println!("{url}");
            io::stdout().flush()?;
            let mut command = process::Command::new("/usr/bin/open");
            command.arg(&url).kill_on_drop(true);
            let opened = time::timeout_at(deadline, rrx_spawn_hygiene::status_tokio(command))
                .await
                .context("cockpit launch code expired")?
                .context("cannot open the cockpit URL")?;
            ensure!(opened.success(), "could not open the cockpit URL");
            match time::timeout_at(deadline, local_socket::receive(&mut peer))
                .await
                .context("cockpit launch code expired")??
            {
                Reply::Exchanged { label } => {
                    println!("{}", parse_label(&label).map_err(anyhow::Error::msg)?)
                }
                Reply::Expired => bail!("cockpit launch code expired"),
                _ => bail!("unexpected cockpit exchange response"),
            }
        }
        (Request::Sessions, Reply::Sessions { sessions }) => {
            for session in &sessions {
                parse_label(&session.label).map_err(anyhow::Error::msg)?;
            }
            println!("{}", serde_json::to_string_pretty(&sessions)?);
        }
        (Request::Revoke { .. }, Reply::Revoked { deliveries }) => {
            println!("{}", serde_json::to_string_pretty(&deliveries)?);
        }
        (Request::Admit { name }, Reply::ConfirmAdmission) => {
            let stdin = io::stdin();
            let stderr = io::stderr();
            ensure!(
                confirm_admission(
                    &name,
                    stdin.lock(),
                    stderr.lock(),
                    stdin.is_terminal(),
                    stderr.is_terminal(),
                )?,
                "admission declined"
            );
            local_socket::send(&mut peer, &AdmissionAnswer { confirmed: true }).await?;
            match local_socket::receive(&mut peer).await? {
                Reply::Admitted { generation } => {
                    println!("{}", serde_json::to_string_pretty(&generation)?)
                }
                Reply::Refused { reason } => {
                    bail!("cockpit refused: {}", serde_json::to_string(&reason)?)
                }
                _ => bail!("unexpected cockpit admission response"),
            }
        }
        (Request::Unadmit { .. }, Reply::Unadmitted { deliveries }) => {
            println!("{}", serde_json::to_string_pretty(&deliveries)?);
        }
        (_, Reply::Refused { reason }) => {
            bail!("cockpit refused: {}", serde_json::to_string(&reason)?)
        }
        _ => bail!("unexpected cockpit response"),
    }
    Ok(())
}

fn binding_reply(reply: Reply) -> Result<()> {
    match reply {
        Reply::BindingChanged { id, version, state } => {
            println!(
                "{}",
                serde_json::json!({ "id": id, "version": version, "state": state })
            );
            Ok(())
        }
        Reply::BindingRefused { reason } if reason == "consent_required" => bail!(
            "cockpit refused binding change: \"consent_required\": in System Settings → Privacy & Security → Automation, under the app that started `rrx cockpit serve`, allow Ghostty"
        ),
        Reply::BindingRefused { reason } => bail!(
            "cockpit refused binding change: {}",
            serde_json::to_string(&reason)?
        ),
        Reply::BindingRejected { reason } => bail!(
            "rrxd refused binding change: {}",
            serde_json::to_string(&reason)?
        ),
        _ => bail!("unexpected cockpit binding response"),
    }
}

async fn serve(rrxd_state: &Path, port: u16) -> Result<()> {
    let listener = Listener::bind(port).await?;
    let port = listener.port()?;
    let local = LocalSocket::bind(rrxd_state).await?;
    let adapter =
        Adapter::product().map_err(|_| anyhow::anyhow!("could not initialise the tmux adapter"))?;
    let ghostty = crate::cockpit::ghostty::Adapter::product();
    let state = State::with_terminals(adapter.clone(), ghostty);
    let (overview, start_sweep) = OverviewClient::channel();
    let overview = overview.with_classifier_of(&local);
    let sweep = start_sweep(rrxd_state.to_path_buf());
    println!("http://127.0.0.1:{port}/");
    let result = tokio::select! {
        result = listener.run(state.clone(), overview.clone()) => result.map_err(anyhow::Error::from),
        result = local.run(port, &state) => result,
        _ = local.observe_bindings(&state) => unreachable!(),
        result = tokio::signal::ctrl_c() => result.map_err(anyhow::Error::from),
        _ = adapter.clone().observe(overview) => unreachable!(),
        _ = async {
            let mut interval = time::interval(COCKPIT_VIEW_INTERVAL);
            interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => {},
                    _ = adapter.changed() => {},
                }
                state.expire().await;
            }
        } => unreachable!(),
    };
    sweep.abort();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    // Mutations: accept piped stdin or hidden stderr, accept an answer other
    // than y, skip checking the digest, or skip printing the digest.
    #[test]
    fn binding_confirmation_requires_terminal_y_and_the_displayed_digest() {
        let text = "{\"operation\":\"unbind\"}\n".to_owned();
        let prompt = Prompt {
            digest: Prompt::digest_of(&text),
            text,
        };
        for (stdin, stderr) in [(false, true), (true, false)] {
            let mut input = io::Cursor::new(b"y\n");
            let mut output = Vec::new();
            assert!(confirm_binding(&prompt, &mut input, &mut output, stdin, stderr).is_err());
            assert_eq!(input.position(), 0);
            assert!(output.is_empty());
        }
        for (answer, expected) in [("y\n", true), ("yes\n", false), ("Y\n", false), ("", false)] {
            let mut output = Vec::new();
            assert_eq!(
                confirm_binding(&prompt, answer.as_bytes(), &mut output, true, true).unwrap(),
                expected
            );
            assert!(
                String::from_utf8(output)
                    .unwrap()
                    .starts_with(&format!("{}SHA-256 {}\n", prompt.text, prompt.digest))
            );
        }
        let wrong = Prompt {
            digest: "bad".into(),
            ..prompt
        };
        assert!(confirm_binding(&wrong, b"y\n".as_slice(), Vec::new(), true, true).is_err());
    }

    /// A valid digest cannot make raw display controls safe to print.
    #[test]
    fn binding_confirmation_refuses_raw_display_controls() {
        let text = "{\"worktree\":\"/fixture/a\u{202e}b\"}\n".to_owned();
        let prompt = Prompt {
            digest: Prompt::digest_of(&text),
            text,
        };
        let mut input = io::Cursor::new(b"y\n");
        let mut output = Vec::new();
        assert!(confirm_binding(&prompt, &mut input, &mut output, true, true).is_err());
        assert_eq!(input.position(), 0);
        assert!(output.is_empty());
    }

    // T-ADMIT mutation: read the answer before printing the complete warning.
    #[test]
    fn t_admit_warns_before_it_accepts_only_y() {
        struct Answer<'a> {
            warning: &'a RefCell<Vec<u8>>,
            answer: &'a [u8],
        }

        impl io::Read for Answer<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.fill_buf()?;
                io::Read::read(&mut self.answer, buf)
            }
        }

        impl io::BufRead for Answer<'_> {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                let warning = self.warning.borrow();
                let text = std::str::from_utf8(&warning).unwrap();
                for required in [
                    "one unguarded first query",
                    "change what the guards, operations and replies mean",
                    "same-UID process can replace the socket",
                    "doc/verification/issue-118.md",
                ] {
                    assert!(text.contains(required));
                }
                Ok(self.answer)
            }

            fn consume(&mut self, amount: usize) {
                self.answer.consume(amount);
            }
        }

        struct Prompt<'a>(&'a RefCell<Vec<u8>>);
        impl io::Write for Prompt<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.borrow_mut().write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        for (answer, expected) in [(b"y\n".as_slice(), true), (b"yes\n", false), (b"\n", false)] {
            let warning = RefCell::new(Vec::new());
            assert_eq!(
                confirm_admission(
                    "s",
                    Answer {
                        warning: &warning,
                        answer
                    },
                    Prompt(&warning),
                    true,
                    true,
                )
                .unwrap(),
                expected
            );
        }
    }

    // Mutation: drop either terminal check and allow y without a visible interactive prompt.
    #[test]
    fn t_admit_requires_terminal_stdin_and_stderr() {
        for (stdin_is_terminal, stderr_is_terminal) in [(false, true), (true, false)] {
            let mut input = io::Cursor::new(b"y\n");
            let mut output = Vec::new();
            assert!(
                confirm_admission(
                    "s",
                    &mut input,
                    &mut output,
                    stdin_is_terminal,
                    stderr_is_terminal
                )
                .is_err()
            );
            assert_eq!(input.position(), 0);
            assert!(output.is_empty());
        }
    }
}
