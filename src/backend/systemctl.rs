use std::process::Output;

use anyhow::{Context, Result, bail};
use log::warn;

use super::{
    Backend,
    model::{UnitId, UnitRuntimeInfo, UnitScope, classify_unit_origin},
};

fn run_output(backend: &Backend, program: &str, args: &[String]) -> Result<Output> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    backend
        .host_command(program, &refs)
        .output()
        .with_context(|| format!("Failed to run {program}"))
}

fn run_text(backend: &Backend, program: &str, args: &[String]) -> Result<String> {
    let output = run_output(backend, program, args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        bail!("{program} failed: {message}");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_timer_schedules(value: &str) -> Vec<String> {
    value
        .split(" }")
        .filter_map(|entry| {
            let entry = entry.trim().trim_start_matches('{').trim();
            let schedule = entry.split("; next_elapse=").next()?.trim();
            if schedule.is_empty() {
                return None;
            }
            let schedule = [
                ("OnActiveUSec=", "OnActiveSec="),
                ("OnBootUSec=", "OnBootSec="),
                ("OnStartupUSec=", "OnStartupSec="),
                ("OnUnitActiveUSec=", "OnUnitActiveSec="),
                ("OnUnitInactiveUSec=", "OnUnitInactiveSec="),
            ]
            .into_iter()
            .find_map(|(internal, directive)| {
                schedule
                    .strip_prefix(internal)
                    .map(|value| format!("{directive}{value}"))
            })
            .unwrap_or_else(|| schedule.to_string());
            Some(schedule)
        })
        .collect()
}

pub fn parse_unit_runtime_info(output: &str) -> UnitRuntimeInfo {
    fn non_empty(value: &str) -> Option<String> {
        match value {
            "" | "[not set]" | "n/a" => None,
            v => Some(v.to_string()),
        }
    }
    let is_service_type = |value: &str| {
        matches!(
            value,
            "simple"
                | "exec"
                | "forking"
                | "oneshot"
                | "dbus"
                | "notify"
                | "notify-reload"
                | "idle"
        )
    };

    let mut info = UnitRuntimeInfo::default();
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key {
            "FragmentPath" => info.fragment_path = value.to_string(),
            "SourcePath" => info.source_path = value.to_string(),
            "DropInPaths" => {
                info.drop_in_paths = value.split_whitespace().map(String::from).collect();
            }
            "Transient" => info.transient = value == "yes",
            "NeedDaemonReload" => info.need_daemon_reload = value == "yes",
            "UnitFilePreset" => info.unit_file_preset = non_empty(value),
            "Triggers" => {
                info.triggers = value.split_whitespace().map(String::from).collect();
            }
            "TriggeredBy" => {
                info.triggered_by = value.split_whitespace().map(String::from).collect();
            }
            "MainPID" => info.main_pid = value.parse().ok().filter(|&pid| pid != 0),
            "MemoryCurrent" => {
                info.memory_current = value.parse().ok().filter(|&v| v != u64::MAX);
            }
            "TasksCurrent" => {
                info.tasks_current = value.parse().ok().filter(|&v| v != u64::MAX);
            }
            "NRestarts" => info.n_restarts = value.parse().ok(),
            "CPUUsageNSec" => {
                info.cpu_usage_nsec = value.parse().ok().filter(|&v| v != u64::MAX);
            }
            "ActiveEnterTimestamp" => info.active_enter_timestamp = non_empty(value),
            "InactiveEnterTimestamp" => info.inactive_enter_timestamp = non_empty(value),
            "Result" => info.result = non_empty(value),
            "ExecMainStatus" => info.exec_main_status = value.parse().ok(),
            "CanReload" => {
                info.can_reload = match value {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => None,
                };
            }
            "LastTriggerUSec" => info.last_trigger = non_empty(value),
            "Unit" => info.triggered_unit = non_empty(value),
            "TimersCalendar" | "TimersMonotonic" => {
                info.timer_schedules.extend(parse_timer_schedules(value));
            }
            "Persistent" => {
                info.persistent = match value {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => None,
                };
            }
            "RandomizedDelayUSec" => info.randomized_delay = non_empty(value),
            "AccuracyUSec" => info.accuracy = non_empty(value),
            "Listen" => {
                if let Some(value) = non_empty(value) {
                    info.listen.push(value);
                }
            }
            "NAccepted" => {
                info.n_accepted = value.parse().ok().filter(|&v| v != u64::MAX);
            }
            "NConnections" => {
                info.n_connections = value.parse().ok().filter(|&v| v != u64::MAX);
            }
            "Where" => info.where_path = non_empty(value),
            "What" => info.what_source = non_empty(value),
            "Type" => {
                if !is_service_type(value) {
                    info.fs_type = non_empty(value);
                }
            }
            "Options" => info.mount_options = non_empty(value),
            "Paths" => {
                if let Some(value) = non_empty(value) {
                    info.paths.push(value);
                }
            }
            _ => {}
        }
    }
    info.origin = classify_unit_origin(
        UnitScope::System,
        &info.fragment_path,
        &info.source_path,
        info.transient,
    );
    info
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerListEntry {
    pub timer: String,
    pub next_elapse: Option<String>,
    pub last_trigger: Option<String>,
    pub activates: Option<String>,
}

/// Parse one `systemctl list-timers --no-legend` row.
///
/// The NEXT/LAST columns are either absolute timestamps
/// (`Fri 2026-07-17 01:09:35 PDT`) or a placeholder (`n/a` on older systemd,
/// `-` on newer). The LEFT/PASSED columns between them vary in width and
/// wording across versions, so instead of counting columns this scans for
/// timestamp-shaped token groups: the first is NEXT, the second is LAST. The
/// final two tokens are the timer and the unit it activates.
pub fn parse_timer_list_line(line: &str) -> Option<TimerListEntry> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let placeholder = |token: &str| token == "n/a" || token == "-";

    let is_date = |token: &str| {
        let bytes = token.as_bytes();
        bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && token.chars().filter(char::is_ascii_digit).count() == 8
    };
    let mut timestamps = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        // A timestamp is 4 tokens: weekday, date, time, timezone.
        if i + 3 < tokens.len() && is_date(tokens[i + 1]) && tokens[i + 2].contains(':') {
            timestamps.push(format!(
                "{} {} {} {}",
                tokens[i],
                tokens[i + 1],
                tokens[i + 2],
                tokens[i + 3]
            ));
            i += 4;
        } else {
            i += 1;
        }
    }

    let last = tokens.last()?;
    let (timer, activates) = if last.ends_with(".timer") {
        (last.to_string(), None)
    } else {
        (
            tokens.get(tokens.len().checked_sub(2)?)?.to_string(),
            Some(last.to_string()).filter(|t| !placeholder(t)),
        )
    };
    if !timer.ends_with(".timer") {
        return None;
    }

    let mut timestamps = timestamps.into_iter();
    let next_elapse = if placeholder(tokens.first()?) {
        None
    } else {
        timestamps.next()
    };
    let last_trigger = timestamps.next();
    Some(TimerListEntry {
        timer,
        next_elapse,
        last_trigger,
        activates,
    })
}

/// Fetch all timers for a scope in one `systemctl list-timers` call, in
/// systemd's order (soonest next trigger first, unscheduled timers last).
pub fn get_timer_list(backend: &Backend, scope: UnitScope) -> Result<Vec<TimerListEntry>> {
    let mut args = vec![
        "--quiet",
        "list-timers",
        "--all",
        "--no-legend",
        "--no-pager",
        "--full",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    if scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    let output = run_text(backend, "systemctl", &args)?;
    Ok(output.lines().filter_map(parse_timer_list_line).collect())
}

fn parse_timer_next_elapse(output: &str) -> Option<String> {
    let line = output.lines().find(|line| !line.trim().is_empty())?;
    parse_timer_list_line(line)?.next_elapse
}

fn get_timer_next_elapse(backend: &Backend, unit: &UnitId) -> Result<Option<String>> {
    let mut args = vec![
        "--quiet",
        "list-timers",
        "--all",
        "--no-legend",
        "--no-pager",
        "--full",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    args.push("--".to_string());
    args.push(unit.name.clone());
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    let output = run_text(backend, "systemctl", &args)?;
    Ok(parse_timer_next_elapse(&output))
}

/// Fetch runtime properties (including the unit file path) for a unit. Uses
/// `systemctl` rather than D-Bus, and timers need one additional `list-timers`
/// call: only that command converts monotonic deadlines into an accurate
/// wall-clock NEXT value.
pub fn get_unit_runtime_info(backend: &Backend, unit: &UnitId) -> Result<UnitRuntimeInfo> {
    const PROPERTIES: &str = "FragmentPath,SourcePath,DropInPaths,Transient,NeedDaemonReload,UnitFilePreset,MainPID,MemoryCurrent,TasksCurrent,NRestarts,CPUUsageNSec,\
                              ActiveEnterTimestamp,InactiveEnterTimestamp,Result,ExecMainStatus,CanReload,Triggers,TriggeredBy,LastTriggerUSec,Unit,\
                              TimersCalendar,TimersMonotonic,Persistent,RandomizedDelayUSec,AccuracyUSec,Listen,NAccepted,NConnections,Where,What,Type,Options,Paths";
    let mut args = vec!["--quiet", "show", "-p", PROPERTIES, "--", &unit.name]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    if !backend.is_remote() {
        args.insert(0, "--timestamp=unix".to_string());
    }
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    let output = run_text(backend, "systemctl", &args)?;
    let mut info = parse_unit_runtime_info(&output);
    info.origin = classify_unit_origin(
        unit.scope,
        &info.fragment_path,
        &info.source_path,
        info.transient,
    );
    if unit.name.ends_with(".timer") {
        match get_timer_next_elapse(backend, unit) {
            Ok(next_elapse) => info.next_elapse = next_elapse,
            Err(error) => warn!("Could not get the next trigger for {}: {error}", unit.name),
        }
    }
    Ok(info)
}

pub fn cat_unit(backend: &Backend, unit: &UnitId) -> Result<String> {
    let mut args = vec![
        "--no-pager".to_string(),
        "cat".to_string(),
        "--".to_string(),
        unit.name.clone(),
    ];
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    run_text(backend, "systemctl", &args)
}

pub fn list_dependencies(backend: &Backend, unit: &UnitId, reverse: bool) -> Result<String> {
    let mut args = vec!["--no-pager".to_string(), "list-dependencies".to_string()];
    if reverse {
        args.push("--reverse".to_string());
    }
    args.push("--".to_string());
    args.push(unit.name.clone());
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    run_text(backend, "systemctl", &args)
}

pub fn systemctl_status(backend: &Backend, unit: &UnitId) -> Result<String> {
    let mut args = vec![
        "--no-pager".to_string(),
        "--full".to_string(),
        "status".to_string(),
        "--".to_string(),
        unit.name.clone(),
    ];
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    let mut full = vec!["SYSTEMD_COLORS=1".to_string(), "systemctl".to_string()];
    full.extend(args);
    let refs: Vec<&str> = full.iter().map(String::as_str).collect();
    let output = backend
        .host_command("env", &refs)
        .output()
        .context("Failed to run systemctl")?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    if !combined.trim().is_empty() {
        return Ok(combined);
    }
    if output.status.success() {
        return Ok(combined);
    }
    bail!("systemctl status failed for {}", unit.name);
}

pub fn verify_unit(backend: &Backend, unit: &UnitId) -> Result<(bool, String)> {
    let mut args = vec!["verify".to_string(), "--".to_string(), unit.name.clone()];
    if unit.scope == UnitScope::User {
        args.insert(0, "--user".to_string());
    }
    let output = run_output(backend, "systemd-analyze", &args)?;
    let success = output.status.success();
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    if !success && combined.trim().is_empty() {
        combined = format!("systemd-analyze verify failed for {}", unit.name);
    }
    Ok((success, combined))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_captured_timer_runtime_output() {
        let output = "FragmentPath=/usr/lib/systemd/system/example.timer\n\
CanReload=yes\n\
NeedDaemonReload=yes\n\
LastTriggerUSec=Wed 2026-07-15 12:00:00 PDT\n\
Unit=example.service\n\
TimersCalendar={ OnCalendar=daily ; next_elapse=Thu 2026-07-16 00:00:00 PDT }\n\
TimersMonotonic={ OnUnitActiveUSec=3h ; next_elapse=3h 4min }\n\
TimersMonotonic={ OnStartupUSec=1h ; next_elapse=1h 4min }\n\
Persistent=yes\n";

        let info = parse_unit_runtime_info(output);

        assert_eq!(info.triggered_unit.as_deref(), Some("example.service"));
        assert_eq!(info.can_reload, Some(true));
        assert!(info.need_daemon_reload);
        assert_eq!(
            info.timer_schedules,
            ["OnCalendar=daily", "OnUnitActiveSec=3h", "OnStartupSec=1h"]
        );
        assert_eq!(info.persistent, Some(true));
    }

    #[test]
    fn parses_service_sentinels_and_networkless_values() {
        let output = "FragmentPath=\n\
SourcePath=/usr/lib/systemd/system/docker.service\n\
Transient=no\n\
MainPID=0\n\
MemoryCurrent=18446744073709551615\n\
TasksCurrent=18446744073709551615\n\
CPUUsageNSec=18446744073709551615\n\
Result=success\n\
ExecMainStatus=0\n\
ActiveEnterTimestamp=[not set]\n\
Triggers=docker.service docker.socket\n\
TriggeredBy=docker.socket\n";

        let info = parse_unit_runtime_info(output);

        assert_eq!(info.main_pid, None);
        assert_eq!(info.memory_current, None);
        assert_eq!(info.tasks_current, None);
        assert_eq!(info.cpu_usage_nsec, None);
        assert_eq!(info.active_enter_timestamp, None);
        assert_eq!(info.result.as_deref(), Some("success"));
        assert_eq!(info.triggers, ["docker.service", "docker.socket"]);
        assert_eq!(info.triggered_by, ["docker.socket"]);
        assert_eq!(info.origin, super::super::model::UnitOrigin::Vendor);
    }

    #[test]
    fn parses_socket_mount_and_path_properties() {
        let output = "Listen=/run/docker.sock (Stream)\n\
NAccepted=42\n\
NConnections=2\n\
Where=/mnt/data\n\
What=/dev/nvme0n1p2\n\
Type=btrfs\n\
Options=rw,noatime\n\
Paths=/etc/foo.conf (PathChanged)\n";
        let info = parse_unit_runtime_info(output);
        assert_eq!(info.listen, ["/run/docker.sock (Stream)"]);
        assert_eq!(info.n_accepted, Some(42));
        assert_eq!(info.n_connections, Some(2));
        assert_eq!(info.where_path.as_deref(), Some("/mnt/data"));
        assert_eq!(info.what_source.as_deref(), Some("/dev/nvme0n1p2"));
        assert_eq!(info.fs_type.as_deref(), Some("btrfs"));
        assert_eq!(info.mount_options.as_deref(), Some("rw,noatime"));
        assert_eq!(info.paths, ["/etc/foo.conf (PathChanged)"]);
    }

    #[test]
    fn service_type_is_not_treated_as_a_filesystem_type() {
        for service_type in [
            "simple",
            "exec",
            "forking",
            "oneshot",
            "dbus",
            "notify",
            "notify-reload",
            "idle",
        ] {
            let info = parse_unit_runtime_info(&format!("Type={service_type}\n"));
            assert_eq!(info.fs_type, None, "Type={service_type}");
        }
    }

    #[test]
    fn parses_list_timers_rows_with_variable_width_columns() {
        let output = "\
Sun 2026-07-19 18:33:22 PDT    14min Sun 2026-07-19 17:33:34 PDT    42min ago anacron.timer anacron.service
Mon 2026-07-20 00:44:19 PDT       6h Mon 2026-07-13 11:23:01 PDT            - fstrim.timer fstrim.service
Sat 2026-07-25 08:22:20 PDT   5 days Mon 2026-07-13 16:07:39 PDT            - update-notifier-motd.timer update-notifier-motd.service
-                                  - -                                      - snapd.snap-repair.timer snapd.snap-repair.service
n/a n/a n/a n/a quiet.timer quiet.service
";
        let entries: Vec<TimerListEntry> =
            output.lines().filter_map(parse_timer_list_line).collect();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].timer, "anacron.timer");
        assert_eq!(
            entries[0].next_elapse.as_deref(),
            Some("Sun 2026-07-19 18:33:22 PDT")
        );
        assert_eq!(
            entries[0].last_trigger.as_deref(),
            Some("Sun 2026-07-19 17:33:34 PDT")
        );
        assert_eq!(entries[0].activates.as_deref(), Some("anacron.service"));
        assert_eq!(
            entries[2].next_elapse.as_deref(),
            Some("Sat 2026-07-25 08:22:20 PDT")
        );
        assert_eq!(
            entries[3],
            TimerListEntry {
                timer: "snapd.snap-repair.timer".into(),
                next_elapse: None,
                last_trigger: None,
                activates: Some("snapd.snap-repair.service".into()),
            }
        );
        assert_eq!(entries[4].next_elapse, None);
        assert_eq!(entries[4].last_trigger, None);
    }

    #[test]
    fn handles_scheduled_but_never_run_timers() {
        let entry = parse_timer_list_line(
            "Mon 2026-07-20 00:00:00 UTC 5h left n/a n/a new.timer new.service",
        )
        .unwrap();
        assert_eq!(
            entry.next_elapse.as_deref(),
            Some("Mon 2026-07-20 00:00:00 UTC")
        );
        assert_eq!(entry.last_trigger, None);

        let entry =
            parse_timer_list_line("- - Sun 2026-07-19 06:22:16 PDT 8h ago ran.timer ran.service")
                .unwrap();
        assert_eq!(entry.next_elapse, None);
        assert_eq!(
            entry.last_trigger.as_deref(),
            Some("Sun 2026-07-19 06:22:16 PDT")
        );
    }

    #[test]
    fn ignores_non_timer_lines() {
        assert_eq!(parse_timer_list_line(""), None);
        assert_eq!(parse_timer_list_line("3 timers listed."), None);
    }
}
