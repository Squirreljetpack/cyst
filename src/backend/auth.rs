//! Privilege escalation and unit mutation dispatch.
//!
//! User scopes and root talk to systemd directly: D-Bus for unit lifecycle and
//! unit-file operations, `systemctl` for the two verbs systemd exposes only as
//! CLI commands (`preset`, `revert`). For system scope as an unprivileged user
//! the configured [`AuthMode`] decides whether to try D-Bus interactive
//! authorization first, use a TTY `systemctl` fallback, run the configured
//! escalation command, or fail without falling back.

use crate::config::{AuthConfig, AuthMode, RemoteEscalate};
use anyhow::{Result, bail};

use super::{
    Backend,
    dbus::{self},
    model::{UnitId, UnitScope},
    running_as_root,
};

/// A systemctl unit/manager mutation the TUI and CLI can request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitOp {
    Start,
    Stop,
    Restart { force_reload: bool },
    Reload,
    Enable { now: bool, runtime: bool },
    Disable { now: bool, runtime: bool },
    Mask { now: bool, runtime: bool },
    Unmask { now: bool, runtime: bool },
    Reenable,
    Preset,
    ResetFailed,
    Kill { signal: String },
    DaemonReload(UnitScope),
    Revert,
}

impl UnitOp {
    /// The `systemctl` arguments (without the program name) for `unit`.
    pub fn systemctl_args_for_unit(&self, unit: &UnitId) -> Vec<String> {
        let mut args = Vec::new();
        if unit.scope == UnitScope::User {
            args.push("--user".to_string());
        }
        self.push_systemctl_args(&mut args, Some(unit.name.as_str()));
        args
    }

    /// The `systemctl` arguments (without the program name) for a scope-level
    /// operation.
    pub fn systemctl_args_for_scope(&self, scope: UnitScope) -> Vec<String> {
        let mut args = Vec::new();
        if scope == UnitScope::User {
            args.push("--user".to_string());
        }
        self.push_systemctl_args(&mut args, None);
        args
    }

    fn push_systemctl_args(&self, args: &mut Vec<String>, unit: Option<&str>) {
        let push_flags = |args: &mut Vec<String>, now: bool, runtime: bool| {
            if now {
                args.push("--now".to_string());
            }
            if runtime {
                args.push("--runtime".to_string());
            }
        };
        let verb = match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart { .. } => "restart",
            Self::Reload => "reload",
            Self::Enable { now, runtime } => {
                args.push("enable".to_string());
                push_flags(args, *now, *runtime);
                if let Some(unit) = unit {
                    args.push(unit.to_string());
                }
                return;
            }
            Self::Disable { now, runtime } => {
                args.push("disable".to_string());
                push_flags(args, *now, *runtime);
                if let Some(unit) = unit {
                    args.push(unit.to_string());
                }
                return;
            }
            Self::Mask { now, runtime } => {
                args.push("mask".to_string());
                push_flags(args, *now, *runtime);
                if let Some(unit) = unit {
                    args.push(unit.to_string());
                }
                return;
            }
            Self::Unmask { now, runtime } => {
                args.push("unmask".to_string());
                push_flags(args, *now, *runtime);
                if let Some(unit) = unit {
                    args.push(unit.to_string());
                }
                return;
            }
            Self::Reenable => "reenable",
            Self::Preset => "preset",
            Self::ResetFailed => "reset-failed",
            Self::Kill { signal } => {
                args.push("kill".to_string());
                args.push("--signal".to_string());
                args.push(signal.clone());
                if let Some(unit) = unit {
                    args.push(unit.to_string());
                }
                return;
            }
            Self::DaemonReload(_) => "daemon-reload",
            Self::Revert => "revert",
        };
        args.push(verb.to_string());
        if let Some(unit) = unit {
            args.push(unit.to_string());
        }
    }

    /// Whether this operation can only be run through `systemctl`, not D-Bus.
    pub fn is_systemctl_only(&self) -> bool {
        matches!(self, Self::Reenable | Self::Preset | Self::Revert)
    }

    /// Whether this operation needs a daemon reload before it runs.
    pub fn forces_daemon_reload(&self) -> bool {
        matches!(self, Self::Restart { force_reload: true })
    }

    /// A short present-participle label for in-flight toasts.
    pub fn progress_label(&self) -> String {
        match self {
            Self::Start => "Starting".to_string(),
            Self::Stop => "Stopping".to_string(),
            Self::Restart { .. } => "Restarting".to_string(),
            Self::Reload => "Reloading".to_string(),
            Self::Enable { .. } => "Enabling".to_string(),
            Self::Disable { .. } => "Disabling".to_string(),
            Self::Mask { .. } => "Masking".to_string(),
            Self::Unmask { .. } => "Unmasking".to_string(),
            Self::Reenable => "Reenabling".to_string(),
            Self::Preset => "Presetting".to_string(),
            Self::ResetFailed => "Resetting failed state for".to_string(),
            Self::Kill { signal } => format!("Sending {signal} to"),
            Self::DaemonReload(_) => "Reloading daemon for".to_string(),
            Self::Revert => "Reverting".to_string(),
        }
    }

    /// A short past-tense prefix for completed toasts.
    pub fn completion_label(&self) -> String {
        match self {
            Self::Start => "Started".to_string(),
            Self::Stop => "Stopped".to_string(),
            Self::Restart { .. } => "Restarted".to_string(),
            Self::Reload => "Reloaded".to_string(),
            Self::Enable { .. } => "Enabled".to_string(),
            Self::Disable { .. } => "Disabled".to_string(),
            Self::Mask { .. } => "Masked".to_string(),
            Self::Unmask { .. } => "Unmasked".to_string(),
            Self::Reenable => "Reenabled".to_string(),
            Self::Preset => "Preset".to_string(),
            Self::ResetFailed => "Reset failed state".to_string(),
            Self::Kill { signal } => format!("Sent {signal}"),
            Self::DaemonReload(_) => "Reloaded daemon".to_string(),
            Self::Revert => "Reverted".to_string(),
        }
    }

    /// An infinitive verb phrase for error toasts (`"Failed to <verb> ..."`).
    pub fn action_verb(&self) -> String {
        match self {
            Self::Start => "start".to_string(),
            Self::Stop => "stop".to_string(),
            Self::Restart { .. } => "restart".to_string(),
            Self::Reload => "reload".to_string(),
            Self::Enable { .. } => "enable".to_string(),
            Self::Disable { .. } => "disable".to_string(),
            Self::Mask { .. } => "mask".to_string(),
            Self::Unmask { .. } => "unmask".to_string(),
            Self::Reenable => "reenable".to_string(),
            Self::Preset => "preset".to_string(),
            Self::ResetFailed => "reset failed state for".to_string(),
            Self::Kill { signal } => format!("send {signal} to"),
            Self::DaemonReload(_) => "reload daemon for".to_string(),
            Self::Revert => "revert".to_string(),
        }
    }
}

/// Outcome of an attempted unit mutation.
pub enum AuthOutcome {
    /// The operation completed directly (D-Bus or a direct `systemctl` call).
    Done,
    /// The TUI must suspend and run the supplied argv commands interactively.
    /// Each inner vector is a complete command (program first), one per unit or
    /// scope; they are run in order.
    NeedsInteractiveFallback {
        argv_per_unit_or_scope: Vec<Vec<String>>,
    },
    /// A remote system mutation needs interactive escalation, and
    /// `auth.remote_escalate = "ask"` requires user confirmation first.
    NeedsRemoteConfirmation {
        argv_per_unit_or_scope: Vec<Vec<String>>,
    },
    /// The operation failed without an interactive fallback.
    Failed(anyhow::Error),
}

/// A unit or a manager scope for [`execute_op`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitOrScope {
    Unit(UnitId),
    Units(Vec<UnitId>),
    Scope(UnitScope),
}

impl From<UnitId> for UnitOrScope {
    fn from(value: UnitId) -> Self {
        Self::Unit(value)
    }
}

impl From<&UnitId> for UnitOrScope {
    fn from(value: &UnitId) -> Self {
        Self::Unit(value.clone())
    }
}

impl From<Vec<UnitId>> for UnitOrScope {
    fn from(value: Vec<UnitId>) -> Self {
        Self::Units(value)
    }
}

impl From<&[UnitId]> for UnitOrScope {
    fn from(value: &[UnitId]) -> Self {
        Self::Units(value.to_vec())
    }
}

impl From<&Vec<UnitId>> for UnitOrScope {
    fn from(value: &Vec<UnitId>) -> Self {
        Self::Units(value.clone())
    }
}

impl From<UnitScope> for UnitOrScope {
    fn from(value: UnitScope) -> Self {
        Self::Scope(value)
    }
}

impl From<&UnitScope> for UnitOrScope {
    fn from(value: &UnitScope) -> Self {
        Self::Scope(*value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthFailure {
    InteractiveRequired,
    AccessDenied,
    Other,
}

fn classify_error(error: &anyhow::Error) -> AuthFailure {
    for cause in error.chain() {
        let text = cause.to_string().to_ascii_lowercase();
        if text.contains("interactiveauthorizationrequired")
            || text.contains("interactive authorization")
            || text.contains("interactive authentication required")
        {
            return AuthFailure::InteractiveRequired;
        }
        if text.contains("accessdenied")
            || text.contains("notauthorized")
            || text.contains("permission denied")
        {
            return AuthFailure::AccessDenied;
        }
    }
    AuthFailure::Other
}

/// Build a complete `systemctl` command argv for one unit, optionally prefixed
/// by the configured escalation command.
pub fn build_systemctl_command(
    unit: &UnitId,
    op: &UnitOp,
    escalate_cmd: Option<&[String]>,
) -> Vec<String> {
    let mut argv = Vec::new();
    if let Some(escalate) = escalate_cmd
        && !escalate.is_empty()
    {
        argv.extend(escalate.iter().cloned());
    }
    argv.push("systemctl".to_string());
    argv.extend(op.systemctl_args_for_unit(unit));
    argv
}

fn daemon_reload_command(scope: UnitScope, escalate_cmd: Option<&[String]>) -> Vec<String> {
    let mut argv = Vec::new();
    if let Some(escalate) = escalate_cmd
        && !escalate.is_empty()
    {
        argv.extend(escalate.iter().cloned());
    }
    argv.push("systemctl".to_string());
    if scope == UnitScope::User {
        argv.push("--user".to_string());
    }
    argv.push("daemon-reload".to_string());
    argv
}

/// True when the backend targets a remote host as `root@`.
fn is_remote_root(backend: &Backend) -> bool {
    backend
        .remote_host()
        .is_some_and(|host| host.starts_with("root@"))
}

fn remote_escalate_prefix<'a>(backend: &Backend, auth_cfg: &'a AuthConfig) -> Option<&'a [String]> {
    (!is_remote_root(backend)).then_some(auth_cfg.escalate_cmd.as_slice())
}

/// The escalation prefix for a system-scope operation, or `None` when the
/// operation needs no escalation (user scope or root).
fn escalate_for_system_non_root(auth_cfg: &AuthConfig) -> Option<&[String]> {
    if running_as_root() {
        None
    } else {
        Some(auth_cfg.escalate_cmd.as_slice())
    }
}

/// Build the interactive edit command for `unit`: `[escalate] systemctl
/// [--user] edit [--full] -- <unit>`. On a remote host this is wrapped with
/// `ssh -t` via [`Backend::interactive_host_command`].
pub fn build_edit_command(
    backend: &Backend,
    unit: &UnitId,
    full: bool,
    auth_cfg: &AuthConfig,
) -> std::process::Command {
    let target_is_root = if backend.is_remote() {
        is_remote_root(backend)
    } else {
        running_as_root()
    };
    let argv = build_edit_argv(unit, full, auth_cfg, target_is_root);
    let Some((program, args)) = argv.split_first() else {
        unreachable!("edit argv is never empty");
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    backend.interactive_host_command(program, &arg_refs)
}

fn build_edit_argv(
    unit: &UnitId,
    full: bool,
    auth_cfg: &AuthConfig,
    target_is_root: bool,
) -> Vec<String> {
    let mut argv = Vec::new();
    let needs_escalation = unit.scope == UnitScope::System && !target_is_root;
    if needs_escalation {
        argv.extend(auth_cfg.escalate_cmd.iter().cloned());
    }
    argv.push("systemctl".to_string());
    if unit.scope == UnitScope::User {
        argv.push("--user".to_string());
    }
    argv.push("edit".to_string());
    if full {
        argv.push("--full".to_string());
    }
    argv.push("--".to_string());
    argv.push(unit.name.clone());
    argv
}

fn systemctl_fallback_for(
    op: &UnitOp,
    unit: &UnitId,
    escalate_cmd: Option<&[String]>,
) -> Vec<String> {
    build_systemctl_command(unit, op, escalate_cmd)
}

async fn stop_after_file_op(backend: &Backend, unit: &UnitId) -> Result<()> {
    match dbus::stop_unit(backend, unit).await {
        Ok(()) => Ok(()),
        // `systemctl disable/mask --now` stops active units; a unit that is not
        // loaded has nothing to stop and must not turn a successful file change
        // into an error.
        Err(err)
            if {
                let text = format!("{err:#}").to_ascii_lowercase();
                text.contains("not loaded") || text.contains("does not exist")
            } =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}

async fn run_dbus_op(backend: &Backend, op: &UnitOp, unit: &UnitId) -> Result<()> {
    match op {
        UnitOp::Start => dbus::start_unit(backend, unit).await,
        UnitOp::Stop => dbus::stop_unit(backend, unit).await,
        UnitOp::Restart { .. } => dbus::restart_unit(backend, unit).await,
        UnitOp::Reload => dbus::reload_unit(backend, unit).await,
        UnitOp::Enable { runtime, now } => {
            dbus::enable_units(backend, std::slice::from_ref(unit), *runtime).await?;
            if *now {
                dbus::start_unit(backend, unit).await?;
            }
            Ok(())
        }
        UnitOp::Disable { runtime, now } => {
            dbus::disable_units(backend, std::slice::from_ref(unit), *runtime).await?;
            if *now {
                stop_after_file_op(backend, unit).await?;
            }
            Ok(())
        }
        UnitOp::Mask { runtime, now } => {
            dbus::mask_units(backend, std::slice::from_ref(unit), *runtime, false).await?;
            if *now {
                stop_after_file_op(backend, unit).await?;
            }
            Ok(())
        }
        UnitOp::Unmask { runtime, .. } => {
            dbus::unmask_units(backend, std::slice::from_ref(unit), *runtime).await
        }
        UnitOp::ResetFailed => dbus::reset_failed_unit(backend, unit).await,
        UnitOp::Kill { signal } => dbus::kill_unit(backend, unit, signal).await,
        UnitOp::DaemonReload(_) => dbus::daemon_reload(backend, unit.scope).await,
        UnitOp::Reenable | UnitOp::Preset | UnitOp::Revert => {
            bail!("{} has no D-Bus operation", op.progress_label())
        }
    }
}

async fn run_systemctl_direct(backend: &Backend, op: &UnitOp, unit: &UnitId) -> Result<()> {
    let args = op.systemctl_args_for_unit(unit);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = backend
        .host_tokio_command("systemctl", &refs)
        .output()
        .await
        .map_err(|err| anyhow::anyhow!("Failed to run systemctl: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        bail!(
            "systemctl {} failed for {}: {message}",
            op.progress_label(),
            unit.name
        );
    }
    Ok(())
}

async fn execute_daemon_reload(
    backend: &Backend,
    scope: UnitScope,
    auth_cfg: &AuthConfig,
) -> AuthOutcome {
    if backend.is_remote() {
        if scope == UnitScope::User {
            return match dbus::daemon_reload(backend, scope).await {
                Ok(()) => AuthOutcome::Done,
                Err(err) => AuthOutcome::Failed(err),
            };
        }
        return match dbus::daemon_reload(backend, scope).await {
            Ok(()) => AuthOutcome::Done,
            Err(err) => match classify_error(&err) {
                AuthFailure::Other => AuthOutcome::Failed(err),
                failure => remote_escalation_outcome(
                    backend,
                    auth_cfg,
                    vec![daemon_reload_command(
                        scope,
                        remote_escalate_prefix(backend, auth_cfg),
                    )],
                    failure,
                    &err,
                ),
            },
        };
    }

    if scope == UnitScope::User || running_as_root() {
        return match dbus::daemon_reload(backend, scope).await {
            Ok(()) => AuthOutcome::Done,
            Err(err) => AuthOutcome::Failed(err),
        };
    }

    match auth_cfg.mode {
        AuthMode::Sudo => AuthOutcome::NeedsInteractiveFallback {
            argv_per_unit_or_scope: vec![daemon_reload_command(
                scope,
                escalate_for_system_non_root(auth_cfg),
            )],
        },
        AuthMode::None => match dbus::daemon_reload(backend, scope).await {
            Ok(()) => AuthOutcome::Done,
            Err(err) => AuthOutcome::Failed(err),
        },
        AuthMode::Auto | AuthMode::Polkit => match dbus::daemon_reload(backend, scope).await {
            Ok(()) => AuthOutcome::Done,
            Err(err) => match classify_error(&err) {
                AuthFailure::Other => AuthOutcome::Failed(err),
                AuthFailure::InteractiveRequired => AuthOutcome::NeedsInteractiveFallback {
                    argv_per_unit_or_scope: vec![daemon_reload_command(scope, None)],
                },
                AuthFailure::AccessDenied => {
                    if auth_cfg.mode == AuthMode::Auto {
                        AuthOutcome::NeedsInteractiveFallback {
                            argv_per_unit_or_scope: vec![daemon_reload_command(
                                scope,
                                escalate_for_system_non_root(auth_cfg),
                            )],
                        }
                    } else {
                        AuthOutcome::NeedsInteractiveFallback {
                            argv_per_unit_or_scope: vec![daemon_reload_command(scope, None)],
                        }
                    }
                }
            },
        },
    }
}

fn remote_escalation_outcome(
    backend: &Backend,
    auth_cfg: &AuthConfig,
    argv: Vec<Vec<String>>,
    failure: AuthFailure,
    original: &anyhow::Error,
) -> AuthOutcome {
    match auth_cfg.remote_escalate {
        RemoteEscalate::Never => {
            let host = backend.remote_host().unwrap_or("remote host");
            let detail = match failure {
                AuthFailure::AccessDenied => "access denied",
                AuthFailure::InteractiveRequired => "interactive authorization required",
                AuthFailure::Other => "permission error",
            };
            AuthOutcome::Failed(anyhow::anyhow!(
                "{original:#}\nRemote escalation to {host} is disabled ([auth] remote_escalate = \"never\"; {detail})"
            ))
        }
        RemoteEscalate::Ask => AuthOutcome::NeedsRemoteConfirmation {
            argv_per_unit_or_scope: argv,
        },
        RemoteEscalate::Auto => AuthOutcome::NeedsInteractiveFallback {
            argv_per_unit_or_scope: argv,
        },
    }
}

/// Execute a mutation, either directly or by reporting argv commands the TUI
/// should run interactively with a TTY.
pub async fn execute_op<T: Into<UnitOrScope>>(
    backend: &Backend,
    op: UnitOp,
    target: T,
    auth_cfg: &AuthConfig,
    auto_daemon_reload: bool,
) -> AuthOutcome {
    let target = target.into();

    if let UnitOp::DaemonReload(scope) = op {
        return execute_daemon_reload(backend, scope, auth_cfg).await;
    }

    let units: Vec<UnitId> = match target {
        UnitOrScope::Unit(unit) => vec![unit],
        UnitOrScope::Units(units) => units,
        UnitOrScope::Scope(_) => {
            return AuthOutcome::Failed(anyhow::anyhow!(
                "Unit required for {}",
                op.progress_label()
            ));
        }
    };
    if units.is_empty() {
        return AuthOutcome::Failed(anyhow::anyhow!("No units specified"));
    }

    let mut scopes: Vec<UnitScope> = Vec::new();
    for unit in &units {
        if !scopes.contains(&unit.scope) {
            scopes.push(unit.scope);
        }
    }

    let mut fallback: Vec<Vec<String>> = Vec::new();
    let mut remote_ask = false;
    let force_reload = op.forces_daemon_reload();
    let is_lifecycle = matches!(op, UnitOp::Start | UnitOp::Restart { .. });
    let escalate_cmd = auth_cfg.escalate_cmd.as_slice();

    for scope in scopes {
        let group: Vec<UnitId> = units
            .iter()
            .filter(|unit| unit.scope == scope)
            .cloned()
            .collect();
        if group.is_empty() {
            continue;
        }

        let mut reload_needed = false;
        if is_lifecycle && (force_reload || auto_daemon_reload) {
            for unit in &group {
                if force_reload {
                    reload_needed = true;
                    break;
                }
                if dbus::unit_need_daemon_reload(backend, unit)
                    .await
                    .unwrap_or(false)
                {
                    reload_needed = true;
                    break;
                }
            }
        }

        if backend.is_remote() {
            if scope == UnitScope::User {
                if reload_needed && let Err(err) = dbus::daemon_reload(backend, scope).await {
                    return AuthOutcome::Failed(err);
                }
                for unit in &group {
                    let result = if op.is_systemctl_only() {
                        run_systemctl_direct(backend, &op, unit).await
                    } else {
                        run_dbus_op(backend, &op, unit).await
                    };
                    if let Err(err) = result {
                        return AuthOutcome::Failed(err);
                    }
                }
                continue;
            }

            // Remote system scope: try D-Bus interactive authorization first,
            // then honor auth.remote_escalate.
            if reload_needed {
                match dbus::daemon_reload(backend, scope).await {
                    Ok(()) => {}
                    Err(err) => match classify_error(&err) {
                        AuthFailure::Other => return AuthOutcome::Failed(err),
                        failure => {
                            let prefix = remote_escalate_prefix(backend, auth_cfg);
                            let mut commands = vec![daemon_reload_command(scope, prefix)];
                            for unit in &group {
                                commands.push(systemctl_fallback_for(&op, unit, prefix));
                            }
                            match auth_cfg.remote_escalate {
                                RemoteEscalate::Never => {
                                    return remote_escalation_outcome(
                                        backend, auth_cfg, commands, failure, &err,
                                    );
                                }
                                RemoteEscalate::Ask => {
                                    remote_ask = true;
                                    fallback.extend(commands);
                                }
                                RemoteEscalate::Auto => fallback.extend(commands),
                            }
                            continue;
                        }
                    },
                }
            }

            let mut remaining = group.iter();
            while let Some(unit) = remaining.next() {
                let result = if op.is_systemctl_only() {
                    run_systemctl_direct(backend, &op, unit).await
                } else {
                    run_dbus_op(backend, &op, unit).await
                };
                if let Err(err) = result {
                    match classify_error(&err) {
                        AuthFailure::Other => return AuthOutcome::Failed(err),
                        failure => {
                            let prefix = remote_escalate_prefix(backend, auth_cfg);
                            let mut commands = vec![systemctl_fallback_for(&op, unit, prefix)];
                            for rest in remaining {
                                commands.push(systemctl_fallback_for(&op, rest, prefix));
                            }
                            match auth_cfg.remote_escalate {
                                RemoteEscalate::Never => {
                                    return remote_escalation_outcome(
                                        backend, auth_cfg, commands, failure, &err,
                                    );
                                }
                                RemoteEscalate::Ask => {
                                    remote_ask = true;
                                    fallback.extend(commands);
                                }
                                RemoteEscalate::Auto => fallback.extend(commands),
                            }
                            break;
                        }
                    }
                }
            }
            continue;
        }

        if scope == UnitScope::User || running_as_root() {
            if reload_needed && let Err(err) = dbus::daemon_reload(backend, scope).await {
                return AuthOutcome::Failed(err);
            }
            for unit in &group {
                let result = if op.is_systemctl_only() {
                    run_systemctl_direct(backend, &op, unit).await
                } else {
                    run_dbus_op(backend, &op, unit).await
                };
                if let Err(err) = result {
                    return AuthOutcome::Failed(err);
                }
            }
            continue;
        }

        // System scope, non-root.
        match auth_cfg.mode {
            AuthMode::Sudo => {
                let escalate = Some(escalate_cmd);
                if reload_needed {
                    fallback.push(daemon_reload_command(scope, escalate));
                }
                for unit in &group {
                    fallback.push(systemctl_fallback_for(&op, unit, escalate));
                }
                continue;
            }
            AuthMode::None => {
                if reload_needed && let Err(err) = dbus::daemon_reload(backend, scope).await {
                    return AuthOutcome::Failed(err);
                }
                for unit in &group {
                    let result = if op.is_systemctl_only() {
                        run_systemctl_direct(backend, &op, unit).await
                    } else {
                        run_dbus_op(backend, &op, unit).await
                    };
                    if let Err(err) = result {
                        return AuthOutcome::Failed(err);
                    }
                }
                continue;
            }
            AuthMode::Auto | AuthMode::Polkit => {}
        }

        // Preset/revert have no D-Bus operation: Auto/Polkit fall back to the
        // TTY systemctl command. Revert edits unit files on disk, so it needs
        // the configured escalation prefix; preset goes through systemctl's
        // Polkit prompt.
        if op.is_systemctl_only() {
            let prefix = matches!(op, UnitOp::Revert).then_some(escalate_cmd);
            for unit in &group {
                fallback.push(systemctl_fallback_for(&op, unit, prefix));
            }
            continue;
        }

        if reload_needed {
            match dbus::daemon_reload(backend, scope).await {
                Ok(()) => {}
                Err(err) => match classify_error(&err) {
                    AuthFailure::Other => return AuthOutcome::Failed(err),
                    failure => {
                        let prefix = choose_escalate(auth_cfg.mode, failure, escalate_cmd);
                        fallback.push(daemon_reload_command(scope, prefix));
                        for unit in &group {
                            fallback.push(systemctl_fallback_for(&op, unit, prefix));
                        }
                        continue;
                    }
                },
            }
        }

        let mut remaining = group.iter();
        while let Some(unit) = remaining.next() {
            match run_dbus_op(backend, &op, unit).await {
                Ok(()) => {}
                Err(err) => match classify_error(&err) {
                    AuthFailure::Other => return AuthOutcome::Failed(err),
                    failure => {
                        let prefix = choose_escalate(auth_cfg.mode, failure, escalate_cmd);
                        fallback.push(systemctl_fallback_for(&op, unit, prefix));
                        for rest in remaining {
                            fallback.push(systemctl_fallback_for(&op, rest, prefix));
                        }
                        break;
                    }
                },
            }
        }
    }

    if fallback.is_empty() {
        AuthOutcome::Done
    } else if remote_ask && backend.is_remote() {
        AuthOutcome::NeedsRemoteConfirmation {
            argv_per_unit_or_scope: fallback,
        }
    } else {
        AuthOutcome::NeedsInteractiveFallback {
            argv_per_unit_or_scope: fallback,
        }
    }
}

fn choose_escalate(
    mode: AuthMode,
    failure: AuthFailure,
    escalate_cmd: &[String],
) -> Option<&[String]> {
    if mode == AuthMode::Auto && failure == AuthFailure::AccessDenied {
        Some(escalate_cmd)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AuthConfig;

    fn unit(name: &str, scope: UnitScope) -> UnitId {
        UnitId::new(name, scope)
    }

    fn cfg(escalate: &[&str]) -> AuthConfig {
        AuthConfig {
            escalate_cmd: escalate.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn unit_op_builds_systemctl_arguments_with_scope_and_flags() {
        let user_unit = unit("foo.service", UnitScope::User);
        let sys_unit = unit("bar.service", UnitScope::System);

        assert_eq!(
            UnitOp::Start.systemctl_args_for_unit(&user_unit),
            ["--user", "start", "foo.service"]
        );
        assert_eq!(
            UnitOp::Enable {
                now: true,
                runtime: true
            }
            .systemctl_args_for_unit(&sys_unit),
            ["enable", "--now", "--runtime", "bar.service"]
        );
        assert_eq!(
            UnitOp::Disable {
                now: false,
                runtime: true
            }
            .systemctl_args_for_unit(&sys_unit),
            ["disable", "--runtime", "bar.service"]
        );
        assert_eq!(
            UnitOp::Kill {
                signal: "SIGKILL".into()
            }
            .systemctl_args_for_unit(&sys_unit),
            ["kill", "--signal", "SIGKILL", "bar.service"]
        );
        assert_eq!(
            UnitOp::Preset.systemctl_args_for_unit(&sys_unit),
            ["preset", "bar.service"]
        );
        assert_eq!(
            UnitOp::Revert.systemctl_args_for_unit(&user_unit),
            ["--user", "revert", "foo.service"]
        );
        assert_eq!(
            UnitOp::Reenable.systemctl_args_for_unit(&sys_unit),
            ["reenable", "bar.service"]
        );
        assert_eq!(
            UnitOp::DaemonReload(UnitScope::System).systemctl_args_for_scope(UnitScope::System),
            ["daemon-reload"]
        );
        assert_eq!(
            UnitOp::DaemonReload(UnitScope::User).systemctl_args_for_scope(UnitScope::User),
            ["--user", "daemon-reload"]
        );
    }

    #[test]
    fn escalation_prefix_is_applied_for_interactive_commands() {
        let sys = unit("nginx.service", UnitScope::System);
        let user = unit("nginx.service", UnitScope::User);
        let auth = cfg(&["run0"]);

        assert_eq!(
            build_systemctl_command(&sys, &UnitOp::Start, Some(&auth.escalate_cmd)),
            ["run0", "systemctl", "start", "nginx.service"]
        );
        assert_eq!(
            build_systemctl_command(&user, &UnitOp::Start, None),
            ["systemctl", "--user", "start", "nginx.service"]
        );
        assert_eq!(
            daemon_reload_command(UnitScope::System, Some(&auth.escalate_cmd)),
            ["run0", "systemctl", "daemon-reload"]
        );
    }

    #[test]
    fn edit_command_escalates_system_scope_locally_and_remotely() {
        let sys = unit("nginx.service", UnitScope::System);
        let user = unit("nginx.service", UnitScope::User);
        let auth = cfg(&["doas"]);

        assert_eq!(
            build_edit_argv(&sys, true, &auth, false),
            ["doas", "systemctl", "edit", "--full", "--", "nginx.service"]
        );
        assert_eq!(
            build_edit_argv(&sys, false, &auth, true),
            ["systemctl", "edit", "--", "nginx.service"]
        );
        assert_eq!(
            build_edit_argv(&user, true, &auth, false),
            [
                "systemctl",
                "--user",
                "edit",
                "--full",
                "--",
                "nginx.service"
            ]
        );
    }

    #[test]
    fn auto_daemon_reload_flags_are_detected() {
        assert!(!UnitOp::Start.forces_daemon_reload());
        assert!(UnitOp::Restart { force_reload: true }.forces_daemon_reload());
        assert!(
            !UnitOp::Restart {
                force_reload: false
            }
            .forces_daemon_reload()
        );
        assert!(UnitOp::Reenable.is_systemctl_only());
        assert!(UnitOp::Preset.is_systemctl_only());
        assert!(UnitOp::Revert.is_systemctl_only());
        assert!(!UnitOp::Start.is_systemctl_only());
    }
}
