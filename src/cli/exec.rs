//! Uniform `systemctl` verb dispatcher (the `external_subcommand` catch-all).

use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    process::Stdio,
    sync::Arc,
};

use anyhow::{Context, Result};
use cba::broc::tty_or_inherit;

use crate::{
    backend::{
        Backend,
        auth::{self, AuthOutcome, UnitOp},
        dbus,
        model::{ScopeFilter, UnitId, UnitRecord, UnitScope},
        resolve::{ResolveError, ResolveMode, resolve_units},
        running_as_root, systemctl,
    },
    cli::{GlobalOpts, display},
    clipboard,
    config::{AppConfig, MMConfig},
    pager,
    tui::{
        self,
        state::view::{ActivationFilter, EnablementFilter, FilterState, all_unit_kinds},
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerbClass {
    ReadOnly,
    Mutating,
    Edit,
    ManagerWide,
    Passthrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPrefilter {
    Active,
    Inactive,
    Failed,
    Enabled,
    Disabled,
    Masked,
}

impl PickerPrefilter {
    pub fn to_filter(self, cfg: &AppConfig) -> FilterState {
        let mut filter = FilterState::from_config(cfg);
        filter.visible_types = all_unit_kinds();
        match self {
            Self::Active => {
                filter.activation = [ActivationFilter::Active].into();
            }
            Self::Inactive => {
                filter.activation = [ActivationFilter::Inactive].into();
            }
            Self::Failed => {
                filter.failed_only = true;
                filter.activation = [ActivationFilter::Failed, ActivationFilter::Pending].into();
            }
            Self::Enabled => {
                filter.enablement = [EnablementFilter::Enabled].into();
            }
            Self::Disabled => {
                filter.enablement = [EnablementFilter::Disabled].into();
            }
            Self::Masked => {
                filter.enablement = [EnablementFilter::Masked].into();
            }
        }
        filter
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerbSpec {
    pub verb: &'static str,
    pub class: VerbClass,
    pub takes_units: bool,
    pub prefilter: Option<PickerPrefilter>,
    pub supports_json: bool,
}

impl VerbSpec {
    pub fn lookup(verb: &str) -> Option<&'static VerbSpec> {
        VERB_SPECS.iter().find(|spec| spec.verb == verb)
    }
}

const fn spec(
    verb: &'static str,
    class: VerbClass,
    takes_units: bool,
    prefilter: Option<PickerPrefilter>,
    supports_json: bool,
) -> VerbSpec {
    VerbSpec {
        verb,
        class,
        takes_units,
        prefilter,
        supports_json,
    }
}

pub static VERB_SPECS: &[VerbSpec] = &[
    spec("status", VerbClass::ReadOnly, true, None, false),
    spec(
        "start",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Inactive),
        false,
    ),
    spec(
        "stop",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Active),
        false,
    ),
    spec(
        "restart",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Active),
        false,
    ),
    spec(
        "reload",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Active),
        false,
    ),
    spec(
        "enable",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Disabled),
        false,
    ),
    spec(
        "disable",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Enabled),
        false,
    ),
    spec("mask", VerbClass::Mutating, true, None, false),
    spec(
        "unmask",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Masked),
        false,
    ),
    spec(
        "kill",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Active),
        false,
    ),
    spec(
        "reset-failed",
        VerbClass::Mutating,
        true,
        Some(PickerPrefilter::Failed),
        false,
    ),
    spec("cat", VerbClass::ReadOnly, true, None, false),
    spec("edit", VerbClass::Edit, true, None, false),
    spec("revert", VerbClass::Mutating, true, None, false),
    spec("preset", VerbClass::Mutating, true, None, false),
    spec("show", VerbClass::ReadOnly, true, None, false),
    spec("list-dependencies", VerbClass::ReadOnly, true, None, false),
    spec("list-timers", VerbClass::ManagerWide, false, None, true),
    spec("list-units", VerbClass::ManagerWide, false, None, true),
    spec("daemon-reload", VerbClass::ManagerWide, false, None, false),
    spec("toggle", VerbClass::Mutating, true, None, false),
    spec("path", VerbClass::ReadOnly, true, None, false),
];

pub fn verbs_footer() -> String {
    let mut out = String::from("Verbs (auto-resolved):\n");
    let mut line = String::new();
    for spec in VERB_SPECS {
        if !line.is_empty() && line.len() + spec.verb.len() + 1 > 76 {
            out.push_str("  ");
            out.push_str(&line);
            out.push('\n');
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(spec.verb);
    }
    if !line.is_empty() {
        out.push_str("  ");
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SplitArgs {
    pub flags: Vec<String>,
    pub units: Vec<String>,
}

const VALUE_LONG_FLAGS: &[&str] = &[
    "--signal",
    "--state",
    "--type",
    "--lines",
    "--property",
    "--output",
    "--job-mode",
    "--preset-mode",
    "--root",
    "--image",
    "--kill-whom",
    "--kill-value",
    "--what",
    "--when",
    "--message",
    "--description",
    "--machine",
    "--host",
    "--context",
];

const VALUE_SHORT_FLAGS: &[char] = &['s', 'n', 't', 'p', 'o', 'H', 'M', 'C'];

fn flag_consumes_next(arg: &str) -> bool {
    if arg.starts_with("--") {
        return !arg.contains('=') && VALUE_LONG_FLAGS.contains(&arg);
    }
    if let Some(cluster) = arg.strip_prefix('-')
        && !cluster.is_empty()
    {
        let mut chars = cluster.chars();
        while let Some(c) = chars.next() {
            if VALUE_SHORT_FLAGS.contains(&c) {
                return chars.next().is_none();
            }
        }
    }
    false
}

/// Separate native `systemctl` flags (keeping their values intact) from
/// positional unit arguments.
pub fn split_args(args: &[String]) -> SplitArgs {
    let mut split = SplitArgs::default();
    let mut i = 0;
    let mut past_separator = false;
    while i < args.len() {
        let arg = &args[i];
        if past_separator {
            split.units.push(arg.clone());
            i += 1;
            continue;
        }
        if arg == "--" {
            past_separator = true;
            split.flags.push(arg.clone());
            i += 1;
            continue;
        }
        if arg.starts_with('-') && arg != "-" {
            split.flags.push(arg.clone());
            if flag_consumes_next(arg) && i + 1 < args.len() {
                split.flags.push(args[i + 1].clone());
                i += 2;
            } else {
                i += 1;
            }
        } else {
            split.units.push(arg.clone());
            i += 1;
        }
    }
    split
}

pub(crate) fn scope_filter(opts: &GlobalOpts, cfg: &AppConfig) -> ScopeFilter {
    if opts.user {
        ScopeFilter::User
    } else if opts.system {
        ScopeFilter::System
    } else {
        match cfg.units.default_scope {
            crate::config::DefaultScope::All => ScopeFilter::All,
            crate::config::DefaultScope::System => ScopeFilter::System,
            crate::config::DefaultScope::User => ScopeFilter::User,
        }
    }
}

pub(crate) fn load_mm_cfg(cfg: &AppConfig) -> MMConfig {
    crate::config::get_mm_cfg(crate::paths::mm_config_path(), cfg.ui.state_display)
}

pub(crate) fn unit_patterns(opts: &GlobalOpts) -> Vec<String> {
    opts.types
        .iter()
        .map(|kind| format!("*.{}", kind.extension()))
        .collect()
}

pub(crate) async fn fetch_records(
    backend: &Backend,
    scope: ScopeFilter,
) -> Result<Vec<UnitRecord>> {
    let list = dbus::fetch_units(backend, scope, &[]).await?;
    let mut records = list.units;
    let mut seen: HashSet<UnitId> = records.iter().map(|record| record.id.clone()).collect();
    if let Ok(files) = dbus::fetch_unit_files(backend, scope, &[]).await {
        for file in files {
            if seen.insert(file.id.clone()) {
                records.push(file);
            }
        }
    }
    Ok(records)
}

pub(crate) enum ResolveFailure {
    NotFound(String),
    Ambiguous(Vec<UnitId>),
    Cancelled,
}

pub(crate) fn print_resolve_failure(failure: ResolveFailure) -> i32 {
    match failure {
        ResolveFailure::NotFound(query) => {
            eprintln!("cyst: unit not found: {query}");
            1
        }
        ResolveFailure::Ambiguous(candidates) => {
            eprintln!("cyst: {}", ResolveError::Ambiguous(candidates));
            2
        }
        ResolveFailure::Cancelled => 1,
    }
}

pub(crate) fn is_interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

fn scope_name(scope: UnitScope) -> &'static str {
    match scope {
        UnitScope::System => "system",
        UnitScope::User => "user",
    }
}

fn prompt_candidate(candidates: &[UnitId]) -> Option<UnitId> {
    eprintln!("Ambiguous unit; choose one:");
    for (index, candidate) in candidates.iter().enumerate() {
        eprintln!(
            "  {}. {} [{}]",
            index + 1,
            candidate.name,
            scope_name(candidate.scope)
        );
    }
    loop {
        eprint!("> ");
        let _ = io::stderr().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        let choice = line.trim();
        if choice.is_empty() || choice.eq_ignore_ascii_case("q") {
            return None;
        }
        if let Ok(index) = choice.parse::<usize>()
            && index >= 1
            && index <= candidates.len()
        {
            return Some(candidates[index - 1].clone());
        }
        eprintln!("Invalid selection");
    }
}

pub(crate) fn resolve_queries(
    records: &[UnitRecord],
    queries: &[String],
    scope: ScopeFilter,
    mode: ResolveMode,
) -> std::result::Result<Vec<UnitId>, ResolveFailure> {
    let mut resolved = Vec::new();
    for query in queries {
        match resolve_units(records, query, scope, mode) {
            Ok(ids) => resolved.extend(ids),
            Err(ResolveError::NotFound(query)) => {
                return Err(ResolveFailure::NotFound(query));
            }
            Err(ResolveError::Ambiguous(candidates)) => {
                if !is_interactive() {
                    return Err(ResolveFailure::Ambiguous(candidates));
                }
                match prompt_candidate(&candidates) {
                    Some(chosen) => resolved.push(chosen),
                    None => return Err(ResolveFailure::Cancelled),
                }
            }
        }
    }
    resolved.sort();
    resolved.dedup();
    Ok(resolved)
}

fn parse_mutation_flags(flags: &[String]) -> ParsedMutationFlags {
    let mut parsed = ParsedMutationFlags::default();
    let mut i = 0;
    while i < flags.len() {
        let flag = flags[i].as_str();
        match flag {
            "--" => {}
            "--now" => parsed.now = true,
            "--runtime" => parsed.runtime = true,
            "--reload" => parsed.force_reload = true,
            "--signal" | "-s" => {
                if let Some(value) = flags.get(i + 1) {
                    parsed.signal = Some(value.clone());
                    i += 1;
                }
            }
            _ => {
                if let Some(value) = flag.strip_prefix("--signal=") {
                    parsed.signal = Some(value.to_string());
                } else if let Some(value) = flag.strip_prefix("-s")
                    && !value.is_empty()
                {
                    parsed.signal = Some(value.trim_start_matches('=').to_string());
                }
            }
        }
        i += 1;
    }
    parsed
}

#[derive(Debug, Default)]
struct ParsedMutationFlags {
    now: bool,
    runtime: bool,
    force_reload: bool,
    signal: Option<String>,
}

fn build_unit_op(verb: &str, flags: &[String]) -> Result<UnitOp> {
    let parsed = parse_mutation_flags(flags);
    let op = match verb {
        "start" => UnitOp::Start,
        "stop" => UnitOp::Stop,
        "restart" => UnitOp::Restart {
            force_reload: parsed.force_reload,
        },
        "reload" => UnitOp::Reload,
        "enable" => UnitOp::Enable {
            now: parsed.now,
            runtime: parsed.runtime,
        },
        "disable" => UnitOp::Disable {
            now: parsed.now,
            runtime: parsed.runtime,
        },
        "mask" => UnitOp::Mask {
            now: parsed.now,
            runtime: parsed.runtime,
        },
        "unmask" => UnitOp::Unmask {
            now: parsed.now,
            runtime: parsed.runtime,
        },
        "kill" => UnitOp::Kill {
            signal: parsed.signal.unwrap_or_else(|| "SIGTERM".to_string()),
        },
        "reset-failed" => UnitOp::ResetFailed,
        "preset" => UnitOp::Preset,
        "revert" => UnitOp::Revert,
        other => anyhow::bail!("unsupported mutation verb: {other}"),
    };
    Ok(op)
}

fn run_interactive_command(mut command: std::process::Command) -> io::Result<i32> {
    let status = command
        .stdin(tty_or_inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    Ok(status
        .code()
        .unwrap_or(if status.success() { 0 } else { 1 }))
}

fn run_interactive(backend: &Backend, argv: &[String]) -> io::Result<i32> {
    let Some((program, args)) = argv.split_first() else {
        return Ok(0);
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = backend.interactive_host_command(program, &arg_refs);
    run_interactive_command(command)
}

async fn print_statuses(backend: &Backend, cfg: &AppConfig, units: &[UnitId]) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }
    let has_system = units.iter().any(|unit| unit.scope == UnitScope::System);
    let has_user = units.iter().any(|unit| unit.scope == UnitScope::User);
    let filter = match (has_system, has_user) {
        (true, true) => ScopeFilter::All,
        (false, true) => ScopeFilter::User,
        _ => ScopeFilter::System,
    };
    match dbus::fetch_units(backend, filter, &[]).await {
        Ok(list) => {
            for id in units {
                if let Some(record) = list.units.iter().find(|record| &record.id == id) {
                    display::print_brief_status(record, &cfg.styles);
                }
            }
        }
        Err(err) => log::debug!("Failed to refresh unit status after mutation: {err:#}"),
    }
    Ok(())
}

async fn finish_auth_outcome(
    outcome: AuthOutcome,
    units: &[UnitId],
    cfg: &AppConfig,
    backend: &Backend,
) -> Result<i32> {
    match outcome {
        AuthOutcome::Done => {
            print_statuses(backend, cfg, units).await?;
            Ok(0)
        }
        AuthOutcome::NeedsInteractiveFallback {
            argv_per_unit_or_scope,
        } => {
            if !is_interactive() {
                eprintln!(
                    "cyst: authentication requires a TTY; run as root or configure [auth] escalation"
                );
                return Ok(1);
            }
            for argv in &argv_per_unit_or_scope {
                match run_interactive(backend, argv) {
                    Ok(0) => {}
                    Ok(code) => return Ok(code),
                    Err(err) => {
                        eprintln!("cyst: failed to run {}: {err}", argv.join(" "));
                        return Ok(1);
                    }
                }
            }
            print_statuses(backend, cfg, units).await?;
            Ok(0)
        }
        AuthOutcome::NeedsRemoteConfirmation {
            argv_per_unit_or_scope,
        } => {
            if !is_interactive() {
                eprintln!("cyst: remote escalation requires a TTY");
                return Ok(1);
            }
            let host = backend.remote_host().unwrap_or("remote host");
            eprintln!("Remote escalation required on {host}:");
            for argv in &argv_per_unit_or_scope {
                eprintln!("  {}", argv.join(" "));
            }
            eprint!("Run with elevated privileges? [y/N] ");
            let _ = io::stderr().flush();
            let mut answer = String::new();
            if io::stdin().read_line(&mut answer).unwrap_or(0) == 0 {
                return Ok(0);
            }
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                return Ok(0);
            }
            for argv in &argv_per_unit_or_scope {
                match run_interactive(backend, argv) {
                    Ok(0) => {}
                    Ok(code) => return Ok(code),
                    Err(err) => {
                        eprintln!("cyst: failed to run {}: {err}", argv.join(" "));
                        return Ok(1);
                    }
                }
            }
            print_statuses(backend, cfg, units).await?;
            Ok(0)
        }
        AuthOutcome::Failed(err) => {
            eprintln!("cyst: {err:#}");
            Ok(1)
        }
    }
}

fn units_scope_filter(units: &[UnitId]) -> ScopeFilter {
    let has_system = units.iter().any(|unit| unit.scope == UnitScope::System);
    let has_user = units.iter().any(|unit| unit.scope == UnitScope::User);
    match (has_system, has_user) {
        (true, true) => ScopeFilter::All,
        (false, true) => ScopeFilter::User,
        _ => ScopeFilter::System,
    }
}

fn emit_pageable(text: &str, code: i32) -> Result<i32> {
    if text.is_empty() {
        return Ok(code);
    }
    let tty = io::stdout().is_terminal();
    if tty && text.lines().count() > 20 {
        pager::page_text(text, false)?;
        return Ok(code);
    }
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    if tty && !text.ends_with('\n') {
        out.write_all(b"\n")?;
    }
    out.flush()?;
    Ok(code)
}

fn capture_systemctl(
    backend: &Backend,
    scope: UnitScope,
    verb: &str,
    flags: &[String],
    units: &[String],
    status_colors: bool,
) -> Result<(i32, String)> {
    let mut args = Vec::new();
    if scope == UnitScope::User {
        args.push("--user".to_string());
    }
    args.push(verb.to_string());
    args.extend(flags.iter().cloned());
    if !flags.iter().any(|flag| flag == "--") {
        args.push("--".to_string());
    }
    args.extend(units.iter().cloned());
    let (program, full_args) = if status_colors {
        let mut full = vec!["SYSTEMD_COLORS=1".to_string(), "systemctl".to_string()];
        full.extend(args);
        ("env", full)
    } else {
        ("systemctl", args)
    };
    let refs: Vec<&str> = full_args.iter().map(String::as_str).collect();
    let output = backend
        .host_command(program, &refs)
        .output()
        .context("Failed to run systemctl")?;
    let code = output.status.code().unwrap_or(1);
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    Ok((code, text))
}

fn group_units_by_scope(units: &[UnitId]) -> Vec<(UnitScope, Vec<String>)> {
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

fn run_readonly_units(
    verb: &str,
    flags: &[String],
    units: &[UnitId],
    backend: &Backend,
) -> Result<i32> {
    if units.is_empty() {
        return Ok(0);
    }
    let mut combined = String::new();
    let mut code = 0;
    if verb == "cat" && flags.is_empty() {
        for unit in units {
            match systemctl::cat_unit(backend, unit) {
                Ok(part) => {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&part);
                }
                Err(err) => {
                    eprintln!("cyst: {err:#}");
                    code = 1;
                }
            }
        }
        return emit_pageable(&combined, code);
    }
    if verb == "status" && flags.is_empty() {
        for unit in units {
            match systemctl::systemctl_status(backend, unit) {
                Ok(part) => {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&part);
                }
                Err(err) => {
                    eprintln!("cyst: {err:#}");
                    code = 1;
                }
            }
        }
        return emit_pageable(&combined, code);
    }
    for (scope, names) in group_units_by_scope(units) {
        let (part_code, part) =
            capture_systemctl(backend, scope, verb, flags, &names, verb == "status")?;
        if part_code != 0 {
            code = part_code;
        }
        if !combined.is_empty() && !part.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&part);
    }
    emit_pageable(&combined, code)
}

fn state_list_from_flags(flags: &[String]) -> Option<Vec<String>> {
    let mut states = Vec::new();
    let mut i = 0;
    while i < flags.len() {
        let flag = flags[i].as_str();
        if flag == "--failed" {
            states.push("failed".to_string());
        } else if let Some(value) = flag.strip_prefix("--state=") {
            states.extend(
                value
                    .split(',')
                    .filter(|state| !state.trim().is_empty())
                    .map(|state| state.trim().to_string()),
            );
        } else if flag == "--state"
            && let Some(value) = flags.get(i + 1)
        {
            states.extend(
                value
                    .split(',')
                    .filter(|state| !state.trim().is_empty())
                    .map(|state| state.trim().to_string()),
            );
            i += 1;
        }
        i += 1;
    }
    (!states.is_empty()).then_some(states)
}

fn unit_matches_state(record: &UnitRecord, state: &str) -> bool {
    let state = state.to_ascii_lowercase();
    match state.as_str() {
        "failed" => record.active_state == "failed",
        "active" => matches!(
            record.active_state.as_str(),
            "active" | "active_entering" | "reloading"
        ),
        "inactive" => record.active_state == "inactive",
        _ => {
            record.load_state.eq_ignore_ascii_case(&state)
                || record.active_state.eq_ignore_ascii_case(&state)
                || record.sub_state.eq_ignore_ascii_case(&state)
                || record
                    .enablement_state
                    .as_deref()
                    .is_some_and(|enablement| enablement.eq_ignore_ascii_case(&state))
        }
    }
}

async fn run_toggle(units: Vec<UnitId>, cfg: &AppConfig, backend: &Backend) -> Result<i32> {
    if units.is_empty() {
        return Ok(0);
    }
    let filter = units_scope_filter(&units);
    let list = dbus::fetch_units(backend, filter, &[]).await?;
    let mut start = Vec::new();
    let mut stop = Vec::new();
    for id in &units {
        let active = list
            .units
            .iter()
            .find(|record| &record.id == id)
            .is_some_and(|record| {
                matches!(
                    record.active_state.as_str(),
                    "active" | "active_entering" | "activating" | "reloading"
                )
            });
        if active {
            stop.push(id.clone());
        } else {
            start.push(id.clone());
        }
    }
    for (op, targets) in [(UnitOp::Stop, stop), (UnitOp::Start, start)] {
        if targets.is_empty() {
            continue;
        }
        let outcome = auth::execute_op(
            backend,
            op,
            targets.clone(),
            &cfg.auth,
            cfg.units.auto_daemon_reload,
        )
        .await;
        let code = finish_auth_outcome(outcome, &targets, cfg, backend).await?;
        if code != 0 {
            return Ok(code);
        }
    }
    Ok(0)
}

fn run_edit(
    flags: &[String],
    units: Vec<UnitId>,
    cfg: &AppConfig,
    backend: &Backend,
) -> Result<i32> {
    if !is_interactive() {
        eprintln!("cyst: edit requires a TTY");
        return Ok(1);
    }
    let full = flags.iter().any(|flag| flag == "--full" || flag == "-f");
    let mut code = 0;
    for unit in &units {
        let command = auth::build_edit_command(backend, unit, full, &cfg.auth);
        match run_interactive_command(command) {
            Ok(0) => {}
            Ok(exit) => return Ok(exit),
            Err(err) => {
                eprintln!("cyst: failed to launch editor for {}: {err}", unit.name);
                return Ok(1);
            }
        }
        if cfg.units.verify_after_edit {
            match systemctl::verify_unit(backend, unit) {
                Ok((true, output)) if output.trim().is_empty() => {}
                Ok((true, output)) => {
                    eprintln!("⚠ verify {}: {}", unit.name, output.trim());
                }
                Ok((false, output)) => {
                    eprintln!("✗ verify {}: {}", unit.name, output.trim());
                    code = 1;
                }
                Err(err) => {
                    eprintln!("verify {} unavailable: {err:#}", unit.name);
                }
            }
        }
    }
    Ok(code)
}

async fn run_path(flags: &[String], units: Vec<UnitId>, backend: &Backend) -> Result<i32> {
    let all = flags.iter().any(|flag| flag == "-a" || flag == "--all");
    let copy = flags.iter().any(|flag| flag == "-c" || flag == "--copy");
    let mut lines = Vec::new();
    for unit in &units {
        let info = systemctl::get_unit_runtime_info(backend, unit).unwrap_or_default();
        let mut paths = Vec::new();
        let primary = if !info.fragment_path.is_empty() {
            Some(info.fragment_path.clone())
        } else if !info.source_path.is_empty() {
            Some(info.source_path.clone())
        } else {
            None
        };
        if let Some(primary) = primary {
            paths.push(primary);
        }
        if all {
            if !info.source_path.is_empty() && !paths.contains(&info.source_path) {
                paths.push(info.source_path.clone());
            }
            for drop_in in &info.drop_in_paths {
                if !paths.contains(drop_in) {
                    paths.push(drop_in.clone());
                }
            }
        }
        if paths.is_empty() {
            paths.push(unit.name.clone());
        }
        lines.extend(paths);
    }
    if copy {
        let text = lines.join("\n");
        clipboard::copy_text_sync(text, false);
    } else {
        for line in &lines {
            println!("{line}");
        }
    }
    Ok(0)
}

async fn run_daemon_reload(opts: &GlobalOpts, cfg: &AppConfig, backend: &Backend) -> Result<i32> {
    let filter = scope_filter(opts, cfg);
    let skip_user_failure = filter == ScopeFilter::All;
    for scope in filter.scopes() {
        let outcome = auth::execute_op(
            backend,
            UnitOp::DaemonReload(scope),
            scope,
            &cfg.auth,
            cfg.units.auto_daemon_reload,
        )
        .await;
        if scope == UnitScope::User
            && skip_user_failure
            && let AuthOutcome::Failed(err) = outcome
        {
            if running_as_root() {
                log::debug!("Skipping user daemon reload while running as root: {err:#}");
            } else {
                log::warn!("Skipping user daemon reload: {err:#}");
            }
            continue;
        }
        let code = finish_auth_outcome(outcome, &[], cfg, backend).await?;
        if code != 0 {
            return Ok(code);
        }
    }
    Ok(0)
}

async fn run_list_units(
    opts: &GlobalOpts,
    cfg: &AppConfig,
    flags: &[String],
    backend: &Backend,
) -> Result<i32> {
    let scope = scope_filter(opts, cfg);
    let patterns = unit_patterns(opts);
    let list = dbus::fetch_units(backend, scope, &patterns).await?;
    let mut states = state_list_from_flags(flags).unwrap_or_default();
    states.extend(opts.state.iter().map(|state| state.as_str().to_string()));
    let states = (!states.is_empty()).then_some(states);
    let units: Vec<UnitRecord> = list
        .units
        .into_iter()
        .filter(|record| {
            states
                .as_ref()
                .is_none_or(|states| states.iter().any(|state| unit_matches_state(record, state)))
        })
        .collect();
    if opts.json {
        display::print_units_json(&units)?;
    } else {
        let table = display::render_units_table(&units, &cfg.styles);
        println!("{table}");
    }
    Ok(0)
}

async fn run_list_timers(opts: &GlobalOpts, cfg: &AppConfig, backend: &Backend) -> Result<i32> {
    let mut entries = Vec::new();
    for scope in scope_filter(opts, cfg).scopes() {
        match systemctl::get_timer_list(backend, scope) {
            Ok(list) => entries.extend(list.into_iter().map(|entry| (scope, entry))),
            Err(err) => {
                if scope == UnitScope::User && !opts.user {
                    if running_as_root() {
                        log::debug!("Skipping user timers while running as root: {err:#}");
                    } else {
                        log::warn!("Skipping user timers: {err:#}");
                    }
                } else {
                    eprintln!("cyst: failed to list timers: {err:#}");
                    return Ok(1);
                }
            }
        }
    }
    if opts.json {
        display::print_timers_json(&entries)?;
    } else {
        let table = display::render_timers_table(&entries, &cfg.styles);
        println!("{table}");
    }
    Ok(0)
}

async fn passthrough(
    opts: &GlobalOpts,
    verb: &str,
    split: &SplitArgs,
    backend: &Backend,
) -> Result<i32> {
    let mut args = Vec::new();
    if opts.user {
        args.push("--user".to_string());
    } else if opts.system {
        args.push("--system".to_string());
    }
    args.push(verb.to_string());
    args.extend(split.flags.iter().cloned());
    args.extend(split.units.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut command = backend.host_tokio_command("systemctl", &refs);
    let stdin = if backend.is_remote() {
        Stdio::null()
    } else {
        tty_or_inherit()
    };
    command
        .stdin(stdin)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = command.status().await.context("Failed to run systemctl")?;
    Ok(status
        .code()
        .unwrap_or(if status.success() { 0 } else { 1 }))
}

pub async fn run(
    args: Vec<OsString>,
    opts: GlobalOpts,
    cfg: AppConfig,
    backend: Arc<Backend>,
) -> Result<i32> {
    let args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let Some((verb, rest)) = args.split_first() else {
        eprintln!("cyst: missing systemctl verb");
        return Ok(1);
    };
    let verb = verb.as_str();
    let split = split_args(rest);
    let scope = scope_filter(&opts, &cfg);

    let Some(spec) = VerbSpec::lookup(verb) else {
        return passthrough(&opts, verb, &split, &backend).await;
    };

    let mode = match spec.class {
        VerbClass::Mutating | VerbClass::Edit => ResolveMode::Mutating,
        _ => ResolveMode::ReadOnly,
    };

    let units = if spec.takes_units {
        if split.units.is_empty() {
            let mm_cfg = load_mm_cfg(&cfg);
            let prefilter = spec.prefilter.map(|prefilter| prefilter.to_filter(&cfg));
            let Some(ids) = tui::run_picker(
                opts.clone(),
                cfg.clone(),
                mm_cfg,
                prefilter,
                backend.clone(),
            )
            .await?
            else {
                return Ok(0);
            };
            ids
        } else {
            let records = match fetch_records(&backend, scope).await {
                Ok(records) => records,
                Err(err) => {
                    eprintln!("cyst: failed to load units: {err:#}");
                    return Ok(1);
                }
            };
            match resolve_queries(&records, &split.units, scope, mode) {
                Ok(ids) => ids,
                Err(failure) => return Ok(print_resolve_failure(failure)),
            }
        }
    } else {
        Vec::new()
    };

    match verb {
        "toggle" => return run_toggle(units, &cfg, &backend).await,
        "path" => return run_path(&split.flags, units, &backend).await,
        "edit" => return run_edit(&split.flags, units, &cfg, &backend),
        "daemon-reload" => return run_daemon_reload(&opts, &cfg, &backend).await,
        "list-units" => return run_list_units(&opts, &cfg, &split.flags, &backend).await,
        "list-timers" => return run_list_timers(&opts, &cfg, &backend).await,
        _ => {}
    }

    match spec.class {
        VerbClass::ReadOnly => run_readonly_units(verb, &split.flags, &units, &backend),
        VerbClass::Mutating => {
            if units.is_empty() {
                return Ok(0);
            }
            let op = match build_unit_op(verb, &split.flags) {
                Ok(op) => op,
                Err(err) => {
                    eprintln!("cyst: {err:#}");
                    return Ok(1);
                }
            };
            let outcome = auth::execute_op(
                &backend,
                op,
                units.clone(),
                &cfg.auth,
                cfg.units.auto_daemon_reload,
            )
            .await;
            finish_auth_outcome(outcome, &units, &cfg, &backend).await
        }
        VerbClass::Edit => run_edit(&split.flags, units, &cfg, &backend),
        VerbClass::ManagerWide | VerbClass::Passthrough => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_keeps_flag_values_with_flags_and_units_separate() {
        let args: Vec<String> = [
            "--now",
            "-n100",
            "--signal=SIGTERM",
            "-s",
            "TERM",
            "--state=failed",
            "nginx",
            "foo.service",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let split = split_args(&args);
        assert_eq!(
            split.flags,
            [
                "--now",
                "-n100",
                "--signal=SIGTERM",
                "-s",
                "TERM",
                "--state=failed",
            ]
        );
        assert_eq!(split.units, ["nginx", "foo.service"]);

        let args: Vec<String> = ["--", "-weird-unit", "normal.service"]
            .into_iter()
            .map(String::from)
            .collect();
        let split = split_args(&args);
        assert_eq!(split.flags, ["--"]);
        assert_eq!(split.units, ["-weird-unit", "normal.service"]);
    }

    #[test]
    fn verb_specs_classify_systemd_and_synthetic_verbs() {
        assert_eq!(
            VerbSpec::lookup("status").unwrap().class,
            VerbClass::ReadOnly
        );
        let enable = VerbSpec::lookup("enable").unwrap();
        assert_eq!(enable.class, VerbClass::Mutating);
        assert_eq!(enable.prefilter, Some(PickerPrefilter::Disabled));
        assert_eq!(VerbSpec::lookup("edit").unwrap().class, VerbClass::Edit);
        assert_eq!(
            VerbSpec::lookup("list-units").unwrap().class,
            VerbClass::ManagerWide
        );
        assert!(VerbSpec::lookup("list-units").unwrap().supports_json);
        assert!(VerbSpec::lookup("list-timers").unwrap().supports_json);
        assert_eq!(
            VerbSpec::lookup("toggle").unwrap().class,
            VerbClass::Mutating
        );
        assert_eq!(VerbSpec::lookup("path").unwrap().class, VerbClass::ReadOnly);
        assert!(VerbSpec::lookup("is-active").is_none());
    }
}
