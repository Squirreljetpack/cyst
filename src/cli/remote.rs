//! Pre-TUI remote-host picker and backend construction for `--host`/`--remote`.

use std::{
    io::{self, Write},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use matchmaker::{MatchError, Matchmaker, nucleo::Worker};

use crate::{
    backend::{
        Backend,
        ssh::{self, SshHost},
    },
    cli::GlobalOpts,
};

const MANUAL_HOST_ENTRY: &str = "Enter host manually…";

/// Pick a remote host from recent hosts and `~/.ssh/config`, with a manual
/// entry fallback. Runs before the main TUI so terminal prompts work.
pub async fn choose_remote_host() -> Result<String> {
    let mut choices = ssh::read_recent_hosts();
    for host in ssh::ssh_config_hosts() {
        if !choices.contains(&host) {
            choices.push(host);
        }
    }
    choices.push(MANUAL_HOST_ENTRY.to_string());

    let worker = Worker::new_single_column();
    worker.append(choices);
    let mm = Matchmaker::new_on_cloneable(worker);
    let selection = match mm.pick_default().await {
        Ok(items) => items.into_iter().next(),
        Err(MatchError::Abort(_)) | Err(MatchError::NoMatch) => None,
        Err(err) => bail!("Remote host selection failed: {err}"),
    };
    let Some(selected) = selection else {
        bail!("Remote host selection cancelled");
    };

    if selected == MANUAL_HOST_ENTRY {
        prompt_manual_host()?.context("No remote host entered")
    } else {
        Ok(selected)
    }
}

fn prompt_manual_host() -> Result<Option<String>> {
    let mut stderr = io::stderr();
    loop {
        write!(stderr, "SSH host: ")?;
        stderr.flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let host = line.trim();
        if !host.is_empty() {
            return Ok(Some(host.to_string()));
        }
    }
}

/// Build the process-wide backend once for the selected `--host`/`--remote`
/// target, connecting the SSH ControlMaster before any TUI starts.
pub async fn create_backend(opts: &GlobalOpts) -> Result<Arc<Backend>> {
    let host = if let Some(host) = opts.host.as_deref() {
        Some(host.to_string())
    } else if opts.remote {
        Some(choose_remote_host().await?)
    } else {
        None
    };

    let Some(host) = host else {
        return Ok(Arc::new(Backend::new()));
    };
    let host = host.trim().to_string();
    eprintln!("Connecting to {host} over SSH…");
    let ssh = SshHost::connect(host)?;
    if let Err(err) = ssh::record_recent_host(&ssh.host) {
        log::warn!("Failed to record recent host {}: {err:#}", ssh.host);
    }
    Ok(Arc::new(Backend::new_remote(ssh)))
}
