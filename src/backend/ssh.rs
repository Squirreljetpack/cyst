//! Remote host support over SSH.
//!
//! A multiplexed SSH master connection is established before the TUI starts
//! so password/2FA prompts can use the terminal. Every later SSH invocation —
//! the D-Bus bridge and non-interactive commands — reuses that master through
//! `ControlPath`. Interactive commands (`edit`, escalation fallback) use
//! `ssh -t` without nulling stdin.

use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};

use super::model::UnitScope;

#[derive(Debug, Clone)]
pub struct SshHost {
    pub host: String,
    pub control_path: PathBuf,
}

impl SshHost {
    /// Establish the ControlMaster connection and verify the remote host has
    /// `systemd-stdio-bridge`.
    pub fn connect(host: impl Into<String>) -> Result<Self> {
        let host = host.into();
        if host.trim().is_empty() {
            bail!("SSH host cannot be empty");
        }
        let runtime_dir = env::var("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| env::temp_dir());
        // %C expands to a hash of local host, remote host, port, and user. Including
        // the local PID keeps concurrent instances from sharing a master.
        let control_path = runtime_dir.join(format!("cyst-ssh-{}-%C", std::process::id()));

        let status = Command::new("ssh")
            .args(["-o", "ControlMaster=auto", "-o"])
            .arg(format!("ControlPath={}", control_path.display()))
            .args([
                "-o",
                "ControlPersist=60",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-N",
                "-f",
                "--",
                &host,
            ])
            .status()
            .context("Failed to run ssh. Is OpenSSH installed?")?;
        if !status.success() {
            bail!("Failed to connect to {host} over SSH");
        }

        let ssh = Self { host, control_path };

        let bridge_check = ssh
            .command("command", &["-v", "systemd-stdio-bridge"])
            .output();
        if !bridge_check
            .map(|output| output.status.success())
            .unwrap_or(false)
        {
            let host = &ssh.host;
            ssh.close_master();
            bail!(
                "systemd-stdio-bridge not found on {host}. It ships with systemd; is {host} running a systemd distro?"
            );
        }

        Ok(ssh)
    }

    fn mux_options_with_batch(&self, batch_mode: &str) -> [String; 4] {
        [
            "-o".into(),
            format!("ControlPath={}", self.control_path.display()),
            "-o".into(),
            format!("BatchMode={batch_mode}"),
        ]
    }

    fn mux_options(&self) -> [String; 4] {
        self.mux_options_with_batch("yes")
    }

    /// Arguments for the `unixexec:` D-Bus transport: run
    /// `systemd-stdio-bridge` on the remote host.
    pub fn bridge_ssh_args(&self, scope: UnitScope) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["-xT".into()];
        args.extend(self.mux_options().map(OsString::from));
        args.push("--".into());
        args.push(OsString::from(&self.host));
        match scope {
            UnitScope::System => {
                // Not `--system`: older systemd releases (<= 245) reject that flag.
                // `-p` with the stable default system bus path works back to 239.
                args.push("systemd-stdio-bridge".into());
                args.push("-p".into());
                args.push("unix:path=/run/dbus/system_bus_socket".into());
            }
            UnitScope::User => {
                // The remote shell word-splits ssh's command string, so the -c
                // payload must be quoted. $(id -u) is expanded by the remote sh.
                args.push("sh".into());
                args.push("-c".into());
                args.push("'exec systemd-stdio-bridge -p unix:path=/run/user/$(id -u)/bus'".into());
            }
        }
        args
    }

    fn invocation_args(
        &self,
        leading: &[&str],
        batch_mode: &str,
        program: &str,
        args: &[&str],
    ) -> Vec<String> {
        let mut ssh_args: Vec<String> = leading.iter().map(|arg| (*arg).to_string()).collect();
        ssh_args.extend(self.mux_options_with_batch(batch_mode));
        ssh_args.push("--".into());
        ssh_args.push(self.host.clone());
        // ssh concatenates the command arguments and hands them to the remote
        // shell, so quote each one.
        ssh_args.push(shell_quote(program));
        ssh_args.extend(args.iter().map(|arg| shell_quote(arg)));
        ssh_args
    }

    /// Build the SSH argv for running a non-interactive command remotely.
    pub fn remote_invocation_args(&self, program: &str, args: &[&str]) -> Vec<String> {
        self.invocation_args(&["-xT"], "yes", program, args)
    }

    /// Build a `std::process::Command` that runs `program args...` on the
    /// remote host without consuming terminal input.
    pub fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args(self.remote_invocation_args(program, args));
        // ssh forwards stdin to the remote command; inheriting the TUI's stdin
        // would steal keystrokes from the terminal.
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Async counterpart of [`SshHost::command`].
    pub fn tokio_command(&self, program: &str, args: &[&str]) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new("ssh");
        cmd.args(self.remote_invocation_args(program, args));
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Build an interactive command using `ssh -t` (no stdin nulling). Used for
    /// remote `edit` and interactive escalation.
    pub fn interactive_command(&self, program: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args(self.invocation_args(&["-t"], "no", program, args));
        cmd
    }

    /// Close the multiplexed master connection.
    pub fn close_master(&self) {
        let _ = Command::new("ssh")
            .args(self.mux_options())
            .args(["-O", "exit", "--", &self.host])
            .stdin(Stdio::null())
            .output();
    }
}

/// Single-quote a string for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Parse literal host aliases from an SSH config string, recursively resolving
/// `Include` directives relative to `base_dir` (~/.ssh). Wildcard entries
/// (`*`, `?`, `!`) are skipped; results are deduplicated in first-seen order.
pub fn parse_ssh_config_hosts(config: &str, base_dir: &Path) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut seen_hosts = HashSet::new();
    let mut visited_files = HashSet::new();
    collect_ssh_config_hosts(
        config,
        base_dir,
        &mut visited_files,
        &mut seen_hosts,
        &mut hosts,
    );
    hosts
}

fn collect_ssh_config_hosts(
    config: &str,
    base_dir: &Path,
    visited_files: &mut HashSet<PathBuf>,
    seen_hosts: &mut HashSet<String>,
    hosts: &mut Vec<String>,
) {
    for line in config.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((keyword, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            for host in value.split_whitespace() {
                if host.contains(['*', '?', '!']) {
                    continue;
                }
                if seen_hosts.insert(host.to_string()) {
                    hosts.push(host.to_string());
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") {
            for pattern in value.split_whitespace() {
                for path in expand_include_path(pattern, base_dir) {
                    let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if !visited_files.insert(key) {
                        continue;
                    }
                    let Ok(contents) = fs::read_to_string(&path) else {
                        continue;
                    };
                    collect_ssh_config_hosts(&contents, base_dir, visited_files, seen_hosts, hosts);
                }
            }
        }
    }
}

fn resolve_include_path(token: &str, base_dir: &Path) -> PathBuf {
    if let Some(rest) = token.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    let path = Path::new(token);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

fn expand_include_path(token: &str, base_dir: &Path) -> Vec<PathBuf> {
    let path = resolve_include_path(token, base_dir);
    let Some(file_pattern) = path.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    if !file_pattern.contains(['*', '?']) {
        return vec![path];
    }
    let parent = path.parent().unwrap_or(base_dir);
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            wildcard_match(file_pattern, name).then(|| entry.path())
        })
        .collect();
    matches.sort();
    matches
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern = pattern.as_bytes();
    let text = text.as_bytes();
    let (mut pi, mut ti) = (0, 0);
    let mut star = None;
    let mut retry = 0;
    while ti < text.len() {
        if pi < pattern.len() && (pattern[pi] == b'?' || pattern[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            retry = ti;
        } else if let Some(star_index) = star {
            pi = star_index + 1;
            retry += 1;
            ti = retry;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == b'*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// Literal hosts declared in `~/.ssh/config` (including `Include` files).
pub fn ssh_config_hosts() -> Vec<String> {
    let Some(home) = env::var_os("HOME") else {
        return Vec::new();
    };
    let base_dir = PathBuf::from(home).join(".ssh");
    let config_path = base_dir.join("config");
    let Ok(contents) = fs::read_to_string(&config_path) else {
        return Vec::new();
    };
    parse_ssh_config_hosts(&contents, &base_dir)
}

fn recent_hosts_path() -> PathBuf {
    crate::paths::state_dir().join("recent_hosts.txt")
}

/// Read the most-recently-used host list, preserving order and dropping
/// duplicates/blank lines.
pub fn read_recent_hosts() -> Vec<String> {
    let Ok(contents) = fs::read_to_string(recent_hosts_path()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| seen.insert((*line).to_string()))
        .map(str::to_string)
        .collect()
}

/// Move `host` to the front of the recent-host MRU file.
pub fn record_recent_host(host: &str) -> Result<()> {
    let mut hosts = read_recent_hosts();
    hosts.retain(|existing| existing != host);
    hosts.insert(0, host.to_string());
    let path = recent_hosts_path();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create state directory {}", parent.display()))?;
    }
    let mut contents = hosts.join("\n");
    if !contents.is_empty() {
        contents.push('\n');
    }
    fs::write(&path, contents)
        .with_context(|| format!("Failed to write recent hosts to {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_matches_posix_single_quoting() {
        assert_eq!(shell_quote("docker.service"), "docker.service");
        assert_eq!(shell_quote("--lines=500"), "--lines=500");
        assert_eq!(shell_quote("foo bar"), "'foo bar'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    fn test_host() -> SshHost {
        SshHost {
            host: "user@example".into(),
            control_path: PathBuf::from("/tmp/ctl-%C"),
        }
    }

    fn args_of(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn remote_invocation_args_quote_arguments_and_use_control_master() {
        let host = test_host();
        assert_eq!(
            host.remote_invocation_args("journalctl", &["--lines=500", "-u", "foo bar.service"]),
            vec![
                "-xT",
                "-o",
                "ControlPath=/tmp/ctl-%C",
                "-o",
                "BatchMode=yes",
                "--",
                "user@example",
                "journalctl",
                "--lines=500",
                "-u",
                "'foo bar.service'",
            ]
        );
        let cmd = host.command("systemctl", &["show", "foo.service"]);
        assert_eq!(cmd.get_program(), "ssh");
        assert_eq!(
            args_of(&cmd),
            host.remote_invocation_args("systemctl", &["show", "foo.service"])
        );
    }

    #[test]
    fn bridge_ssh_args_target_system_and_user_buses() {
        let host = test_host();
        let system: Vec<String> = host
            .bridge_ssh_args(UnitScope::System)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            system,
            vec![
                "-xT",
                "-o",
                "ControlPath=/tmp/ctl-%C",
                "-o",
                "BatchMode=yes",
                "--",
                "user@example",
                "systemd-stdio-bridge",
                "-p",
                "unix:path=/run/dbus/system_bus_socket",
            ]
        );

        let user: Vec<String> = host
            .bridge_ssh_args(UnitScope::User)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            user,
            vec![
                "-xT",
                "-o",
                "ControlPath=/tmp/ctl-%C",
                "-o",
                "BatchMode=yes",
                "--",
                "user@example",
                "sh",
                "-c",
                "'exec systemd-stdio-bridge -p unix:path=/run/user/$(id -u)/bus'",
            ]
        );
    }

    #[test]
    fn interactive_command_uses_tty_with_batch_mode_no() {
        let host = test_host();
        let cmd = host.interactive_command("sudo", &["systemctl", "edit", "foo bar.service"]);
        assert_eq!(cmd.get_program(), "ssh");
        assert_eq!(
            args_of(&cmd),
            vec![
                "-t",
                "-o",
                "ControlPath=/tmp/ctl-%C",
                "-o",
                "BatchMode=no",
                "--",
                "user@example",
                "sudo",
                "systemctl",
                "edit",
                "'foo bar.service'",
            ]
        );
    }

    #[test]
    fn parse_ssh_config_hosts_resolves_includes_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("hosts.conf"),
            "Host staging db\n  HostName staging.example.com\nHost prod\n",
        )
        .unwrap();
        let config = r#"
Host prod web
  HostName prod.example.com

Include hosts.conf
Include hosts.conf

host *.internal !bastion
  User deploy

HOST prod # duplicate
  HostName prod.example.com
"#;
        let hosts = parse_ssh_config_hosts(config, dir.path());
        assert_eq!(hosts, ["prod", "web", "staging", "db"]);
    }

    #[test]
    fn parse_ssh_config_hosts_guards_include_cycles() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.conf"), "Host a\nInclude a.conf\n").unwrap();
        let hosts = parse_ssh_config_hosts("Include a.conf\nHost root\n", dir.path());
        assert_eq!(hosts, ["a", "root"]);
    }
}
