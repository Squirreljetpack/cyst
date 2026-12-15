pub mod auth;
pub mod dbus;
pub mod format;
pub mod journal;
pub mod model;
pub mod resolve;
pub mod ssh;
pub mod systemctl;

use std::{
    ffi::OsString,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

use tokio::sync::OnceCell;
use zbus::Connection;

use journal::LogDiagnostic;
use model::UnitScope;

/// Process-wide backend facade. Connections are created lazily and live for the
/// duration of the session. Remote hosts route every command through SSH and
/// use a `systemd-stdio-bridge` unixexec D-Bus transport.
#[derive(Default)]
pub struct Backend {
    ssh: Option<ssh::SshHost>,
    shutdown_called: AtomicBool,
    system_connection: OnceCell<Connection>,
    user_connection: OnceCell<Connection>,
    system_journal_access: OnceCell<Option<LogDiagnostic>>,
    user_journal_access: OnceCell<Option<LogDiagnostic>>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Backend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn new_remote(ssh: ssh::SshHost) -> Self {
        let mut backend = Self::new();
        backend.ssh = Some(ssh);
        backend
    }

    pub fn is_remote(&self) -> bool {
        self.ssh.is_some()
    }

    pub fn remote_host(&self) -> Option<&str> {
        self.ssh.as_ref().map(|ssh| ssh.host.as_str())
    }

    /// Close the SSH ControlMaster, if any.
    pub fn shutdown(&self) {
        if self.shutdown_called.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(ssh) = &self.ssh {
            ssh.close_master();
        }
    }

    pub async fn connection(&self, scope: UnitScope) -> anyhow::Result<Connection> {
        let cell = match scope {
            UnitScope::System => &self.system_connection,
            UnitScope::User => &self.user_connection,
        };
        let connection = cell
            .get_or_try_init(|| async {
                if let Some(ssh) = &self.ssh {
                    let transport = zbus::address::Transport::Unixexec(
                        zbus::address::transport::Unixexec::new(
                            "ssh".into(),
                            Some(OsString::from("ssh")),
                            ssh.bridge_ssh_args(scope),
                        ),
                    );
                    let address = zbus::Address::from(transport);
                    zbus::connection::Builder::address(address)?.build().await
                } else {
                    match scope {
                        UnitScope::System => Connection::system().await,
                        UnitScope::User => Connection::session().await,
                    }
                }
            })
            .await?;
        Ok(connection.clone())
    }

    pub(super) fn journal_access_cell(&self, scope: UnitScope) -> &OnceCell<Option<LogDiagnostic>> {
        match scope {
            UnitScope::System => &self.system_journal_access,
            UnitScope::User => &self.user_journal_access,
        }
    }

    /// Build a non-interactive command, locally or over SSH.
    pub fn host_command(&self, program: &str, args: &[&str]) -> Command {
        if let Some(ssh) = &self.ssh {
            return ssh.command(program, args);
        }
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Async counterpart of [`Backend::host_command`].
    pub fn host_tokio_command(&self, program: &str, args: &[&str]) -> tokio::process::Command {
        if let Some(ssh) = &self.ssh {
            return ssh.tokio_command(program, args);
        }
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args);
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Build an interactive command (an editor or `sudo`/escalation prompt),
    /// locally or with `ssh -t` on a remote host. Callers configure stdio.
    pub fn interactive_host_command(&self, program: &str, args: &[&str]) -> Command {
        if let Some(ssh) = &self.ssh {
            return ssh.interactive_command(program, args);
        }
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd
    }
}

pub fn running_as_root() -> bool {
    nix::unistd::geteuid().is_root()
}
