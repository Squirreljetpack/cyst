use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::{
    Backend,
    dbus::unit_object_path,
    model::{UnitId, UnitScope},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalSource {
    Unit(UnitId),
    All(Option<UnitScope>),
    Kernel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalQuery {
    pub source: JournalSource,
    /// `0` means unlimited.
    pub lines: usize,
    /// `None` means all boots; `Some(0)` is the current boot and negative
    /// values select previous boots (`-1` = previous).
    pub boot: Option<i32>,
    pub priority: Option<String>,
    pub grep: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
}

impl Default for JournalQuery {
    fn default() -> Self {
        Self {
            source: JournalSource::All(None),
            lines: 0,
            boot: None,
            priority: None,
            grep: None,
            since: None,
            until: None,
        }
    }
}

/// Map bare journal time specs like `5m` or `2h` to relative forms (`-5m`),
/// while leaving keywords (`today`, `yesterday`), already-relative values
/// (`-5m`), and absolute timestamps untouched.
pub fn normalize_journal_time(input: &str) -> String {
    let bytes = input.as_bytes();
    if bytes.len() >= 2
        && bytes[..bytes.len() - 1].iter().all(u8::is_ascii_digit)
        && matches!(bytes[bytes.len() - 1], b's' | b'm' | b'h' | b'd')
    {
        format!("-{input}")
    } else {
        input.to_string()
    }
}

fn journal_scope(query: &JournalQuery) -> Option<UnitScope> {
    match &query.source {
        JournalSource::Unit(unit) => Some(unit.scope),
        JournalSource::All(scope) => *scope,
        JournalSource::Kernel => None,
    }
}

fn push_journal_source(args: &mut Vec<String>, query: &JournalQuery) {
    match &query.source {
        JournalSource::Unit(unit) => {
            args.push("--unit".to_string());
            args.push(unit.name.clone());
        }
        JournalSource::All(_) => {}
        JournalSource::Kernel => args.push("-k".to_string()),
    }
}

fn push_journal_filters(args: &mut Vec<String>, query: &JournalQuery) {
    if let Some(boot) = query.boot {
        args.push("--boot".to_string());
        if boot != 0 {
            args.push(boot.to_string());
        }
    }
    if let Some(priority) = query.priority.as_deref() {
        let priority = priority.trim();
        if !priority.is_empty() && priority != "all" {
            args.push("-p".to_string());
            args.push(priority.to_string());
        }
    }
    if let Some(grep) = query.grep.as_deref()
        && !grep.is_empty()
    {
        args.push(format!("--grep={grep}"));
    }
    if let Some(since) = query.since.as_deref() {
        let since = normalize_journal_time(since.trim());
        if !since.is_empty() {
            args.push(format!("--since={since}"));
        }
    }
    if let Some(until) = query.until.as_deref() {
        let until = normalize_journal_time(until.trim());
        if !until.is_empty() {
            args.push(format!("--until={until}"));
        }
    }
}

/// Human-readable `journalctl` arguments for the fullscreen pager.
pub fn journal_pager_args(query: &JournalQuery, follow: bool, reverse: bool) -> Vec<String> {
    let mut args = Vec::new();
    if journal_scope(query) == Some(UnitScope::User) {
        args.push("--user".to_string());
    }
    args.push("--no-pager".to_string());
    if reverse {
        args.push("--reverse".to_string());
    }
    if follow {
        args.push("--follow".to_string());
    }
    if query.lines == 0 {
        if follow {
            args.push("--no-tail".to_string());
        }
    } else {
        args.push(format!("--lines={}", query.lines));
    }
    push_journal_source(&mut args, query);
    push_journal_filters(&mut args, query);
    args
}

fn colored_journal_args(args: &[String], systemd_colors: bool) -> Vec<String> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push(format!(
        "SYSTEMD_COLORS={}",
        if systemd_colors { "1" } else { "0" }
    ));
    full.push("journalctl".to_string());
    full.extend(args.iter().cloned());
    full
}

/// Build a `journalctl` command that lets journalctl emit (or omit) its own
/// `SYSTEMD_COLORS` styling instead of re-coloring JSON output.
pub fn journal_command(
    backend: &Backend,
    args: &[String],
    systemd_colors: bool,
) -> std::process::Command {
    let full = colored_journal_args(args, systemd_colors);
    let refs: Vec<&str> = full.iter().map(String::as_str).collect();
    backend.host_command("env", &refs)
}

/// Async counterpart of [`journal_command`].
pub fn journal_tokio_command(
    backend: &Backend,
    args: &[String],
    systemd_colors: bool,
) -> tokio::process::Command {
    let full = colored_journal_args(args, systemd_colors);
    let refs: Vec<&str> = full.iter().map(String::as_str).collect();
    backend.host_tokio_command("env", &refs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogDiagnostic {
    NeverRun { unit_name: String },
    JournalInaccessible { error: String },
    PermissionDenied { error: String },
    NoLogsRecorded { unit_name: String },
    NoLogsStatusUnknown { unit_name: String, reason: String },
    LimitedJournalAccess,
    JournalctlError { stderr: String },
}

impl LogDiagnostic {
    pub fn message(&self) -> String {
        self.message_for(None)
    }

    pub fn message_for(&self, remote_host: Option<&str>) -> String {
        match self {
            Self::NeverRun { unit_name } => {
                format!("No logs: {unit_name} has never been started")
            }
            Self::JournalInaccessible { error } => {
                format!("Cannot access journal: {error}\n\nCheck that systemd-journald is running")
            }
            Self::PermissionDenied { error } => {
                format!("Permission denied: {error}\n\nTry: sudo cyst")
            }
            Self::NoLogsRecorded { unit_name } => {
                format!(
                    "No logs recorded for {unit_name} (unit has run but produced no journal output)"
                )
            }
            Self::NoLogsStatusUnknown { unit_name, reason } => {
                format!(
                    "No logs found for {unit_name} (could not check whether it has ever run: {reason})"
                )
            }
            Self::LimitedJournalAccess => {
                let location = remote_host
                    .map(|host| format!(" on {host}"))
                    .unwrap_or_default();
                format!(
                    "No access to system logs{location}: this user can only see its own journal entries.\n\nTo fix, run: sudo usermod -aG systemd-journal $USER\n(takes effect on next login)"
                )
            }
            Self::JournalctlError { stderr } => format!("journalctl error: {stderr}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HasRun {
    Yes,
    No,
    Unknown(String),
}

pub async fn check_unit_has_run(backend: &Backend, unit: &UnitId) -> HasRun {
    async fn check(backend: &Backend, unit: &UnitId) -> Result<bool> {
        let connection = backend.connection(unit.scope).await?;
        let path = unit_object_path(&unit.name)?;
        let proxy = super::dbus::UnitProxy::new(&connection, path).await?;
        let timestamp = proxy.active_enter_timestamp_monotonic().await?;
        Ok(timestamp > 0)
    }

    match tokio::time::timeout(Duration::from_secs(10), check(backend, unit)).await {
        Ok(Ok(true)) => HasRun::Yes,
        Ok(Ok(false)) => HasRun::No,
        Ok(Err(error)) => {
            log::warn!("Error checking whether {} has run: {error}", unit.name);
            HasRun::Unknown(error.to_string())
        }
        Err(_) => {
            log::warn!("Timed out checking whether {} has run", unit.name);
            HasRun::Unknown("timed out after 10s".to_string())
        }
    }
}

pub fn journalctl_warns_about_limited_access(stderr: &str) -> bool {
    stderr.contains("Users in groups") || stderr.contains("not seeing messages from other users")
}

pub fn parse_journalctl_error(stderr: &str) -> LogDiagnostic {
    let stderr_lower = stderr.to_lowercase();

    if stderr_lower.contains("insufficient permissions") {
        // older systemd (e.g. 239 on EL8): journalctl exits nonzero with "No journal files
        // were opened due to insufficient permissions" instead of succeeding with a warning
        LogDiagnostic::LimitedJournalAccess
    } else if stderr_lower.contains("permission denied") || stderr_lower.contains("access denied") {
        LogDiagnostic::PermissionDenied {
            error: stderr.trim().to_string(),
        }
    } else if stderr_lower.contains("no such file") || stderr_lower.contains("failed to open") {
        LogDiagnostic::JournalInaccessible {
            error: stderr.trim().to_string(),
        }
    } else {
        LogDiagnostic::JournalctlError {
            stderr: stderr.trim().to_string(),
        }
    }
}

async fn check_journal_access(backend: &Backend, scope: UnitScope) -> Option<LogDiagnostic> {
    let cell = backend.journal_access_cell(scope);
    if let Some(cached) = cell.get() {
        return cached.clone();
    }

    let diagnostic = async {
        let mut args = vec!["--lines=1"];
        if scope == UnitScope::User {
            args.insert(0, "--user");
        }
        let output = match backend
            .host_tokio_command("journalctl", &args)
            .output()
            .await
        {
            Ok(output) => output,
            Err(error) => {
                return Some(LogDiagnostic::JournalInaccessible {
                    error: error.to_string(),
                });
            }
        };
        let stderr = String::from_utf8_lossy(&output.stderr);
        if scope == UnitScope::System && journalctl_warns_about_limited_access(&stderr) {
            return Some(LogDiagnostic::LimitedJournalAccess);
        }
        if output.status.success() {
            None
        } else {
            Some(parse_journalctl_error(stderr.trim()))
        }
    }
    .await;

    if matches!(
        &diagnostic,
        None | Some(LogDiagnostic::LimitedJournalAccess)
    ) {
        match cell.set(diagnostic.clone()) {
            Ok(()) => diagnostic,
            Err(_) => cell.get().cloned().unwrap_or(diagnostic),
        }
    } else {
        diagnostic
    }
}

pub async fn diagnose_missing_logs(backend: &Backend, unit: &UnitId) -> LogDiagnostic {
    if let Some(diagnostic) = check_journal_access(backend, unit.scope).await {
        return diagnostic;
    }

    match check_unit_has_run(backend, unit).await {
        HasRun::No => LogDiagnostic::NeverRun {
            unit_name: unit.name.clone(),
        },
        HasRun::Yes => LogDiagnostic::NoLogsRecorded {
            unit_name: unit.name.clone(),
        },
        HasRun::Unknown(reason) => LogDiagnostic::NoLogsStatusUnknown {
            unit_name: unit.name.clone(),
            reason,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_journal_time_only_touches_bare_relative_values() {
        assert_eq!(normalize_journal_time("5m"), "-5m");
        assert_eq!(normalize_journal_time("2h"), "-2h");
        assert_eq!(normalize_journal_time("30s"), "-30s");
        assert_eq!(normalize_journal_time("7d"), "-7d");
        assert_eq!(normalize_journal_time("today"), "today");
        assert_eq!(normalize_journal_time("yesterday"), "yesterday");
        assert_eq!(normalize_journal_time("-5m"), "-5m");
        assert_eq!(
            normalize_journal_time("2026-12-15 10:00"),
            "2026-12-15 10:00"
        );
    }

    #[test]
    fn detects_journal_access_warning_and_old_systemd_error() {
        let stderr = "Hint: You are currently not seeing messages from other users and the system.\n      Users in groups 'adm', 'systemd-journal' can see all messages.";
        assert!(journalctl_warns_about_limited_access(stderr));
        assert!(!journalctl_warns_about_limited_access("-- No entries --"));

        let diagnostic =
            parse_journalctl_error("No journal files were opened due to insufficient permissions.");
        assert!(matches!(diagnostic, LogDiagnostic::LimitedJournalAccess));
        assert!(matches!(
            parse_journalctl_error("Permission denied"),
            LogDiagnostic::PermissionDenied { .. }
        ));
        assert!(matches!(
            parse_journalctl_error("No such file or directory"),
            LogDiagnostic::JournalInaccessible { .. }
        ));
    }
}
