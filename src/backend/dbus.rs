use std::path::Path;

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use log::{debug, warn};
use zbus::{
    proxy,
    zvariant::{ObjectPath, OwnedObjectPath},
};

use super::{
    Backend,
    model::{
        ScopeFilter, UnitId, UnitKind, UnitRecord, UnitScope, classify_unit_origin,
        unescape_systemd_name,
    },
    running_as_root,
};

type RawUnit = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

#[proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1",
    gen_blocking = false
)]
pub trait Manager {
    #[zbus(name = "StartUnit", allow_interactive_auth)]
    fn start_unit(&self, name: String, mode: String) -> zbus::Result<OwnedObjectPath>;

    #[zbus(name = "StopUnit", allow_interactive_auth)]
    fn stop_unit(&self, name: String, mode: String) -> zbus::Result<OwnedObjectPath>;

    #[zbus(name = "RestartUnit", allow_interactive_auth)]
    fn restart_unit(&self, name: String, mode: String) -> zbus::Result<OwnedObjectPath>;

    #[zbus(name = "ReloadUnit", allow_interactive_auth)]
    fn reload_unit(&self, name: String, mode: String) -> zbus::Result<OwnedObjectPath>;

    #[zbus(name = "KillUnit", allow_interactive_auth)]
    fn kill_unit(&self, name: String, whom: String, signal: i32) -> zbus::Result<()>;

    #[zbus(name = "EnableUnitFiles", allow_interactive_auth)]
    fn enable_unit_files(
        &self,
        files: Vec<String>,
        runtime: bool,
        force: bool,
    ) -> zbus::Result<(bool, Vec<(String, String, String)>)>;

    #[zbus(name = "DisableUnitFiles", allow_interactive_auth)]
    fn disable_unit_files(
        &self,
        files: Vec<String>,
        runtime: bool,
    ) -> zbus::Result<Vec<(String, String, String)>>;

    #[zbus(name = "MaskUnitFiles", allow_interactive_auth)]
    fn mask_unit_files(
        &self,
        files: Vec<String>,
        runtime: bool,
        force: bool,
    ) -> zbus::Result<Vec<(String, String, String)>>;

    #[zbus(name = "UnmaskUnitFiles", allow_interactive_auth)]
    fn unmask_unit_files(
        &self,
        files: Vec<String>,
        runtime: bool,
    ) -> zbus::Result<Vec<(String, String, String)>>;

    #[zbus(name = "ResetFailedUnit", allow_interactive_auth)]
    fn reset_failed_unit(&self, name: String) -> zbus::Result<()>;

    #[zbus(name = "Reload", allow_interactive_auth)]
    fn reload(&self) -> zbus::Result<()>;

    #[zbus(name = "Subscribe")]
    fn subscribe(&self) -> zbus::Result<()>;

    #[zbus(name = "ListUnitsByPatterns")]
    fn list_units_by_patterns(
        &self,
        states: Vec<String>,
        patterns: Vec<String>,
    ) -> zbus::Result<Vec<RawUnit>>;

    #[zbus(name = "ListUnitFilesByPatterns")]
    fn list_unit_files_by_patterns(
        &self,
        states: Vec<String>,
        patterns: Vec<String>,
    ) -> zbus::Result<Vec<(String, String)>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1",
    assume_defaults = false,
    gen_blocking = false
)]
pub trait Unit {
    #[zbus(property)]
    fn active_enter_timestamp_monotonic(&self) -> zbus::Result<u64>;

    #[zbus(property)]
    fn need_daemon_reload(&self) -> zbus::Result<bool>;
}

pub fn encode_as_dbus_object_path(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("_{byte:02x}"));
        }
    }
    encoded
}

pub fn get_unit_path(full_unit_name: &str) -> String {
    format!(
        "/org/freedesktop/systemd1/unit/{}",
        encode_as_dbus_object_path(full_unit_name)
    )
}

pub fn unit_object_path(full_unit_name: &str) -> zbus::Result<ObjectPath<'static>> {
    ObjectPath::try_from(get_unit_path(full_unit_name))
        .map(|path| path.into_owned())
        .map_err(Into::into)
}

fn raw_unit_to_record(raw: RawUnit, scope: UnitScope) -> UnitRecord {
    let (
        name,
        description,
        load_state,
        active_state,
        sub_state,
        _followed,
        _path,
        _job_id,
        _job_type,
        _job_path,
    ) = raw;
    let id = UnitId::new(name, scope);
    let kind = UnitKind::from_unit_name(&id.name);
    let stem = unescape_systemd_name(id.unit_stem());
    let is_template = id.is_template();
    UnitRecord {
        id,
        kind,
        stem,
        is_template,
        description,
        load_state,
        active_state,
        sub_state,
        enablement_state: None,
        file_path: None,
        need_daemon_reload: false,
        origin: classify_unit_origin(scope, "", "", false),
        runtime: None,
    }
}

async fn fetch_scope_units(
    backend: &Backend,
    scope: UnitScope,
    patterns: &[String],
) -> Result<Vec<UnitRecord>> {
    let connection = backend.connection(scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    let raw = manager
        .list_units_by_patterns(Vec::new(), patterns.to_vec())
        .await?;
    let mut units: Vec<UnitRecord> = raw
        .into_iter()
        .map(|unit| raw_unit_to_record(unit, scope))
        .collect();
    units.sort_by_key(|unit| unit.id.name.to_lowercase());
    Ok(units)
}

/// Loaded units plus the scopes whose query actually succeeded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceList {
    pub units: Vec<UnitRecord>,
    pub refreshed_scopes: Vec<UnitScope>,
}

/// Subscribe to systemd manager lifecycle signals (`JobRemoved`, `UnitNew`,
/// `UnitRemoved`, `Reloading`) for one bus scope. Fails cleanly when
/// `Manager.Subscribe()` is unavailable on a restricted connection.
pub async fn subscribe_unit_signals(
    backend: &Backend,
    scope: UnitScope,
) -> Result<zbus::MessageStream> {
    let connection = backend.connection(scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    manager
        .subscribe()
        .await
        .context("systemd Manager.Subscribe failed")?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.systemd1")?
        .path("/org/freedesktop/systemd1")?
        .interface("org.freedesktop.systemd1.Manager")?
        .build();
    zbus::MessageStream::for_match_rule(rule, &connection, Some(128))
        .await
        .context("Failed to create systemd manager signal stream")
}

/// Fetch loaded units for the selected scope(s). In `All` mode a failure of
/// the user bus (root, WSL, remote without a user manager) is skipped.
pub async fn fetch_units(
    backend: &Backend,
    scope: ScopeFilter,
    patterns: &[String],
) -> Result<ServiceList> {
    match scope {
        ScopeFilter::System => Ok(ServiceList {
            units: fetch_scope_units(backend, UnitScope::System, patterns).await?,
            refreshed_scopes: vec![UnitScope::System],
        }),
        ScopeFilter::User => Ok(ServiceList {
            units: fetch_scope_units(backend, UnitScope::User, patterns).await?,
            refreshed_scopes: vec![UnitScope::User],
        }),
        ScopeFilter::All => {
            let (system, user) = tokio::join!(
                fetch_scope_units(backend, UnitScope::System, patterns),
                fetch_scope_units(backend, UnitScope::User, patterns),
            );
            let mut units = system?;
            let mut refreshed_scopes = vec![UnitScope::System];
            match user {
                Ok(user) => {
                    units.extend(user);
                    refreshed_scopes.push(UnitScope::User);
                }
                Err(error) if backend.is_remote() => {
                    let host = backend.remote_host().unwrap_or("remote host");
                    warn!(
                        "Skipping user units on {host}: no active user manager or lingering session for the SSH user ({error:#})"
                    );
                }
                Err(error) if running_as_root() => {
                    debug!("Skipping user units while running as root: {error:#}");
                }
                Err(error) => {
                    warn!("Skipping user units because the user bus is unavailable: {error:#}");
                }
            }
            units.sort_by_key(|unit| unit.id.name.to_lowercase());
            Ok(ServiceList {
                units,
                refreshed_scopes,
            })
        }
    }
}

fn raw_unit_file_to_record(path: &str, state: &str, scope: UnitScope) -> Option<UnitRecord> {
    if state == "alias" {
        return None;
    }
    let name = Path::new(path).file_name()?.to_str()?.to_string();
    let id = UnitId::new(name, scope);
    let kind = UnitKind::from_unit_name(&id.name);
    let stem = unescape_systemd_name(id.unit_stem());
    let is_template = id.is_template();
    Some(UnitRecord {
        id,
        kind,
        stem,
        is_template,
        description: String::new(),
        load_state: "not-loaded".to_string(),
        active_state: "inactive".to_string(),
        sub_state: "dead".to_string(),
        enablement_state: Some(state.to_string()),
        file_path: Some(path.to_string()),
        need_daemon_reload: false,
        origin: classify_unit_origin(scope, path, "", false),
        runtime: None,
    })
}

async fn fetch_scope_unit_files(
    backend: &Backend,
    scope: UnitScope,
    patterns: &[String],
) -> Result<Vec<UnitRecord>> {
    let connection = backend.connection(scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    let files = manager
        .list_unit_files_by_patterns(Vec::new(), patterns.to_vec())
        .await?;
    let mut records: Vec<UnitRecord> = files
        .into_iter()
        .filter_map(|(path, state)| raw_unit_file_to_record(&path, &state, scope))
        .collect();
    records.sort_by_key(|unit| unit.id.name.to_lowercase());
    Ok(records)
}

/// Fetch available unit files (including disabled/masked ones) for the selected
/// scope(s), skipping alias duplicates.
pub async fn fetch_unit_files(
    backend: &Backend,
    scope: ScopeFilter,
    patterns: &[String],
) -> Result<Vec<UnitRecord>> {
    match scope {
        ScopeFilter::System => fetch_scope_unit_files(backend, UnitScope::System, patterns).await,
        ScopeFilter::User => fetch_scope_unit_files(backend, UnitScope::User, patterns).await,
        ScopeFilter::All => {
            let (system, user) = tokio::join!(
                fetch_scope_unit_files(backend, UnitScope::System, patterns),
                fetch_scope_unit_files(backend, UnitScope::User, patterns),
            );
            let mut records = system?;
            match user {
                Ok(user) => records.extend(user),
                Err(error) if backend.is_remote() => {
                    let host = backend.remote_host().unwrap_or("remote host");
                    warn!(
                        "Skipping user unit files on {host}: no active user manager or lingering session for the SSH user ({error:#})"
                    );
                }
                Err(error) if running_as_root() => {
                    debug!("Skipping user unit files while running as root: {error:#}");
                }
                Err(error) => {
                    warn!(
                        "Skipping user unit files because the user bus is unavailable: {error:#}"
                    );
                }
            }
            records.sort_by_key(|unit| unit.id.name.to_lowercase());
            Ok(records)
        }
    }
}

async fn subscribe_job_removed(
    connection: &zbus::Connection,
    manager: &ManagerProxy<'_>,
) -> Option<zbus::MessageStream> {
    if let Err(err) = manager.subscribe().await {
        debug!("Manager.Subscribe failed, skipping JobRemoved wait: {err}");
        return None;
    }
    let rule = match zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.systemd1")
        .and_then(|b| b.path("/org/freedesktop/systemd1"))
        .and_then(|b| b.interface("org.freedesktop.systemd1.Manager"))
        .and_then(|b| b.member("JobRemoved"))
    {
        Ok(builder) => builder.build(),
        Err(err) => {
            debug!("Failed to build JobRemoved match rule: {err}");
            return None;
        }
    };
    match zbus::MessageStream::for_match_rule(rule, connection, Some(64)).await {
        Ok(stream) => Some(stream),
        Err(err) => {
            debug!("Failed to create JobRemoved signal stream: {err}");
            None
        }
    }
}

async fn wait_for_job(
    mut stream: zbus::MessageStream,
    job_path: &OwnedObjectPath,
    unit_name: &str,
    action: &str,
) -> Result<()> {
    while let Some(msg) = stream.next().await {
        let msg = msg.context("D-Bus signal stream error")?;
        let Ok((_id, removed_job, _unit, result)) =
            msg.body().deserialize::<(u32, OwnedObjectPath, String, String)>()
        else {
            continue;
        };
        if &removed_job == job_path {
            if result == "done" {
                return Ok(());
            }
            bail!("Failed to {action} {unit_name}: job {result}");
        }
    }
    bail!("D-Bus signal stream ended while waiting to {action} {unit_name}");
}

#[derive(Clone, Copy)]
enum UnitJobOp {
    Start,
    Stop,
    Restart,
    Reload,
}

impl UnitJobOp {
    fn action(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Reload => "reload",
        }
    }
}

async fn run_unit_job(backend: &Backend, unit: &UnitId, op: UnitJobOp) -> Result<()> {
    let connection = backend.connection(unit.scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    let stream = subscribe_job_removed(&connection, &manager).await;
    let action = op.action();
    let name = unit.name.clone();
    let job_path = match op {
        UnitJobOp::Start => manager.start_unit(name, "replace".into()).await,
        UnitJobOp::Stop => manager.stop_unit(name, "replace".into()).await,
        UnitJobOp::Restart => manager.restart_unit(name, "replace".into()).await,
        UnitJobOp::Reload => manager.reload_unit(name, "replace".into()).await,
    }
    .with_context(|| format!("Failed to {action} {}", unit.name))?;
    if let Some(stream) = stream {
        wait_for_job(stream, &job_path, &unit.name, action).await?;
    }
    Ok(())
}

pub async fn start_unit(backend: &Backend, unit: &UnitId) -> Result<()> {
    run_unit_job(backend, unit, UnitJobOp::Start).await
}

pub async fn stop_unit(backend: &Backend, unit: &UnitId) -> Result<()> {
    run_unit_job(backend, unit, UnitJobOp::Stop).await
}

pub async fn restart_unit(backend: &Backend, unit: &UnitId) -> Result<()> {
    run_unit_job(backend, unit, UnitJobOp::Restart).await
}

pub async fn reload_unit(backend: &Backend, unit: &UnitId) -> Result<()> {
    run_unit_job(backend, unit, UnitJobOp::Reload).await
}

/// Query the cached `NeedDaemonReload` property for one unit over D-Bus.
pub async fn unit_need_daemon_reload(backend: &Backend, unit: &UnitId) -> Result<bool> {
    let connection = backend.connection(unit.scope).await?;
    let path = get_unit_path(&unit.name);
    let proxy = UnitProxy::builder(&connection).path(path)?.build().await?;
    proxy
        .need_daemon_reload()
        .await
        .with_context(|| format!("Failed to read NeedDaemonReload for {}", unit.name))
}

pub async fn daemon_reload(backend: &Backend, scope: UnitScope) -> Result<()> {
    let connection = backend.connection(scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    let context = match scope {
        UnitScope::System => {
            "Failed to reload units, probably because superuser permissions are needed. Try running `sudo systemctl daemon-reload`"
        }
        UnitScope::User => "Failed to reload units. Try running `systemctl --user daemon-reload`",
    };
    manager.reload().await.context(context)?;
    Ok(())
}

fn group_by_scope(units: &[UnitId]) -> Vec<(UnitScope, Vec<String>)> {
    [UnitScope::System, UnitScope::User]
        .into_iter()
        .filter_map(|scope| {
            let names: Vec<String> = units
                .iter()
                .filter(|unit| unit.scope == scope)
                .map(|unit| unit.name.clone())
                .collect();
            (!names.is_empty()).then_some((scope, names))
        })
        .collect()
}

fn log_changes(changes: &[(String, String, String)]) {
    for (change_type, name, destination) in changes {
        debug!("{change_type}: {name} -> {destination}");
    }
}

pub async fn enable_units(backend: &Backend, units: &[UnitId], runtime: bool) -> Result<()> {
    for (scope, names) in group_by_scope(units) {
        let connection = backend.connection(scope).await?;
        let manager = ManagerProxy::new(&connection).await?;
        let labels = names.join(", ");
        let (_, changes) = manager
            .enable_unit_files(names, runtime, false)
            .await
            .with_context(|| format!("Failed to enable {labels}"))?;
        log_changes(&changes);
        manager
            .reload()
            .await
            .with_context(|| format!("Failed to reload manager after enabling {labels}"))?;
    }
    Ok(())
}

pub async fn disable_units(backend: &Backend, units: &[UnitId], runtime: bool) -> Result<()> {
    for (scope, names) in group_by_scope(units) {
        let connection = backend.connection(scope).await?;
        let manager = ManagerProxy::new(&connection).await?;
        let labels = names.join(", ");
        let changes = manager
            .disable_unit_files(names, runtime)
            .await
            .with_context(|| format!("Failed to disable {labels}"))?;
        log_changes(&changes);
        manager
            .reload()
            .await
            .with_context(|| format!("Failed to reload manager after disabling {labels}"))?;
    }
    Ok(())
}

pub async fn mask_units(
    backend: &Backend,
    units: &[UnitId],
    runtime: bool,
    force: bool,
) -> Result<()> {
    for (scope, names) in group_by_scope(units) {
        let connection = backend.connection(scope).await?;
        let manager = ManagerProxy::new(&connection).await?;
        let labels = names.join(", ");
        let changes = manager
            .mask_unit_files(names, runtime, force)
            .await
            .with_context(|| format!("Failed to mask {labels}"))?;
        log_changes(&changes);
        manager
            .reload()
            .await
            .with_context(|| format!("Failed to reload manager after masking {labels}"))?;
    }
    Ok(())
}

pub async fn unmask_units(backend: &Backend, units: &[UnitId], runtime: bool) -> Result<()> {
    for (scope, names) in group_by_scope(units) {
        let connection = backend.connection(scope).await?;
        let manager = ManagerProxy::new(&connection).await?;
        let labels = names.join(", ");
        let changes = manager
            .unmask_unit_files(names, runtime)
            .await
            .with_context(|| format!("Failed to unmask {labels}"))?;
        log_changes(&changes);
        manager
            .reload()
            .await
            .with_context(|| format!("Failed to reload manager after unmasking {labels}"))?;
    }
    Ok(())
}

pub async fn reset_failed_unit(backend: &Backend, unit: &UnitId) -> Result<()> {
    let connection = backend.connection(unit.scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    manager
        .reset_failed_unit(unit.name.clone())
        .await
        .with_context(|| format!("Failed to reset failed state for {}", unit.name))?;
    Ok(())
}

fn parse_signal(signal: &str) -> Result<i32> {
    let signal = signal.trim();
    if let Ok(number) = signal.parse::<i32>() {
        if number <= 0 {
            bail!("Invalid signal {signal}");
        }
        return Ok(number);
    }
    let upper = signal.to_ascii_uppercase();
    let name = if upper.starts_with("SIG") {
        upper
    } else {
        format!("SIG{upper}")
    };
    if let Ok(signal) = name.parse::<nix::sys::signal::Signal>() {
        return Ok(signal as i32);
    }
    bail!("Invalid signal {signal}")
}

pub async fn kill_unit(backend: &Backend, unit: &UnitId, signal: &str) -> Result<()> {
    let signal_num = parse_signal(signal)?;
    let connection = backend.connection(unit.scope).await?;
    let manager = ManagerProxy::new(&connection).await?;
    manager
        .kill_unit(unit.name.clone(), "all".into(), signal_num)
        .await
        .with_context(|| format!("Failed to send signal {signal} to {}", unit.name))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_unit_names_as_dbus_object_paths() {
        assert_eq!(encode_as_dbus_object_path("test.service"), "test_2eservice");
        assert_eq!(
            encode_as_dbus_object_path("test-with-hyphen.service"),
            "test_2dwith_2dhyphen_2eservice"
        );
        assert_eq!(
            encode_as_dbus_object_path("proc-sys-fs-binfmt_misc.automount"),
            "proc_2dsys_2dfs_2dbinfmt_5fmisc_2eautomount"
        );
        assert_eq!(
            get_unit_path("getty@tty1.service"),
            "/org/freedesktop/systemd1/unit/getty_40tty1_2eservice"
        );
    }

    #[test]
    fn parses_signal_names_and_rejects_nonpositive_numbers() {
        let term = nix::sys::signal::Signal::SIGTERM as i32;
        assert_eq!(parse_signal("TERM").unwrap(), term);
        assert_eq!(parse_signal("SIGTERM").unwrap(), term);
        assert_eq!(parse_signal("15").unwrap(), 15);
        assert!(parse_signal("0").is_err());
        assert!(parse_signal("-9").is_err());
        assert!(parse_signal("not-a-signal").is_err());
    }
}
