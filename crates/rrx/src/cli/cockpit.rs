use crate::cockpit::{
    limits::{COCKPIT_VIEW_INTERVAL, LAUNCH_CODE_TTL},
    local_socket::{self, LocalSocket, Reply, Request},
    projection::OverviewClient,
    server::{Listener, State},
};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use std::{
    io::{self, Write},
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
        Command::Revoke { session, all } => {
            ensure!(session.is_some() != all, "select one session or --all");
            Request::Revoke { session }
        }
    };
    let mut peer = local_socket::connect(state, &request).await?;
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
            let opened = time::timeout_at(
                deadline,
                process::Command::new("/usr/bin/open")
                    .arg(&url)
                    .kill_on_drop(true)
                    .status(),
            )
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
        (_, Reply::Refused { reason }) => {
            bail!("cockpit refused: {}", serde_json::to_string(&reason)?)
        }
        _ => bail!("unexpected cockpit response"),
    }
    Ok(())
}

async fn serve(rrxd_state: &Path, port: u16) -> Result<()> {
    let listener = Listener::bind(port).await?;
    let port = listener.port()?;
    let local = LocalSocket::bind(rrxd_state).await?;
    let state = State::disabled();
    let (overview, start_sweep) = OverviewClient::channel();
    let sweep = start_sweep(rrxd_state.to_path_buf());
    println!("http://127.0.0.1:{port}/");
    let result = tokio::select! {
        result = listener.run(state.clone(), overview) => result.map_err(anyhow::Error::from),
        result = local.run(port, &state) => result,
        result = tokio::signal::ctrl_c() => result.map_err(anyhow::Error::from),
        _ = async {
            let mut interval = time::interval(COCKPIT_VIEW_INTERVAL);
            interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                state.expire().await;
            }
        } => unreachable!(),
    };
    sweep.abort();
    result
}
