//! `Interrupt::Execute` payloads and handlers for the fullscreen pager,
//! interactive editing, and privilege-escalation fallbacks.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use cba::broc::tty_or_inherit;
use matchmaker::utils::{span_to_ansi, text_to_ansi};
use ratatui::text::Span;

use crate::{
    backend::{
        Backend,
        auth::build_edit_command,
        journal,
        model::{UnitId, UnitOrigin},
        systemctl,
    },
    config::LogOrder,
    pager,
    tui::{
        action::CystAction,
        previewer,
        state::{
            GLOBAL, TOAST, ToastStyle, UNITS,
            view::{JournalSourceMode, PreviewMode, VIEW},
        },
    },
};

/// Discriminant staged in `STORE` and consumed by the execute interrupt handler.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecuteAction {
    EditOverride = 0,
    EditFull = 1,
    PageLogs = 2,
    PageUnit = 3,
    AuthFallback = 4,
    ViewSourcePath = 5,
    PageHelp = 6,
    ShowPreview = 7,
    PagePreview = 8,
}

/// Typed arguments carried through `STORE` for [`ExecuteAction`].
#[derive(Debug, Clone)]
pub struct ExecutePayload {
    pub action: ExecuteAction,
    pub unit: UnitId,
    pub argv: Vec<Vec<String>>,
    pub text: Option<String>,
    pub source: JournalSourceMode,
    pub preview_mode: Option<PreviewMode>,
}

impl ExecutePayload {
    pub fn new(action: ExecuteAction, unit: UnitId) -> Self {
        Self {
            action,
            unit,
            argv: Vec::new(),
            text: None,
            source: JournalSourceMode::Unit,
            preview_mode: None,
        }
    }

    pub fn logs(unit: UnitId, source: JournalSourceMode) -> Self {
        let mut payload = Self::new(ExecuteAction::PageLogs, unit);
        payload.source = source;
        payload
    }

    pub fn preview(unit: UnitId, mode: PreviewMode) -> Self {
        let mut payload = Self::new(ExecuteAction::PagePreview, unit);
        payload.preview_mode = Some(mode);
        payload
    }

    pub fn auth_fallback(argv: Vec<Vec<String>>) -> Self {
        Self {
            action: ExecuteAction::AuthFallback,
            unit: UnitId::default(),
            argv,
            text: None,
            source: JournalSourceMode::Unit,
            preview_mode: None,
        }
    }

    pub fn preview_text(text: String) -> Self {
        Self {
            action: ExecuteAction::ShowPreview,
            unit: UnitId::default(),
            argv: Vec::new(),
            text: Some(text),
            source: JournalSourceMode::Unit,
            preview_mode: None,
        }
    }
}

/// Run the staged action. Called from the render thread while the TUI is
/// suspended by `Interrupt::Execute`.
pub fn handle(payload: ExecutePayload) {
    match payload.action {
        ExecuteAction::PageLogs => page_logs(payload.unit, payload.source),
        ExecuteAction::PagePreview => {
            page_preview_mode(payload.unit, payload.preview_mode.unwrap_or_default())
        }
        ExecuteAction::PageUnit => page_unit(payload.unit),
        ExecuteAction::EditOverride => edit_unit(payload.unit, false),
        ExecuteAction::EditFull => edit_unit(payload.unit, true),
        ExecuteAction::AuthFallback => run_auth_fallback(payload.argv),
        ExecuteAction::ViewSourcePath => view_source_path(payload.unit),
        ExecuteAction::PageHelp => page_help(),
        ExecuteAction::ShowPreview => page_preview(payload.text.as_deref().unwrap_or_default()),
    }
}

fn page_preview(text: &str) {
    if text.trim().is_empty() {
        TOAST::notice(ToastStyle::Warning, "Nothing to page in the preview");
        return;
    }
    if let Err(err) = pager::page_text(text, true) {
        log::error!("Preview pager failed: {err}");
        TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
    }
}

fn page_help() {
    let heading = GLOBAL::mm_cfg().help.heading_style();
    let body = include_str!("../../assets/help/main.txt").trim_end();
    // the asset opens with a one-line title
    let (title, rest) = body.split_once('\n').unwrap_or((body, ""));
    let mut text = span_to_ansi(&Span::styled(title, heading));
    if !rest.is_empty() {
        text.push('\n');
        text.push_str(rest);
    }
    let binds = text_to_ansi(&previewer::help_text());
    if !binds.trim().is_empty() {
        text.push_str("\n\n");
        text.push_str(&span_to_ansi(&Span::styled("Binds", heading)));
        text.push('\n');
        text.push_str(&binds);
    }
    if let Err(err) = pager::page_text(&text, true) {
        log::error!("Help pager failed: {err}");
        TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
    }
}

fn page_preview_mode(unit: UnitId, mode: PreviewMode) {
    let text = previewer::render_preview_for_pager(&unit, mode);
    let ansi = text_to_ansi(&text);
    if ansi.trim().is_empty() {
        TOAST::notice(ToastStyle::Warning, "Nothing to page in the preview");
        return;
    }
    if let Err(err) = pager::page_text(&ansi, true) {
        log::error!("Preview pager failed: {err}");
        TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
    }
}

fn page_logs(unit: UnitId, source: JournalSourceMode) {
    let query = previewer::current_journal_query(&unit, source);
    let order = VIEW::journal_order();
    let follow = order == LogOrder::Follow;
    let reverse = order == LogOrder::Newest;
    let args = journal::journal_pager_args(&query, follow, reverse);
    let mut command = journal::journal_command(GLOBAL::backend(), &args, VIEW::journal_color());
    command.stdout(Stdio::piped());

    match command.spawn() {
        Ok(child) => {
            let result = if follow {
                pager::page_child_streaming(child)
            } else {
                pager::page_child(child)
            };
            match result {
                Ok(true) => {}
                Ok(false) => TOAST::notice(ToastStyle::Warning, "journalctl exited with an error"),
                Err(err) => {
                    log::error!("Logs pager failed: {err}");
                    TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
                }
            }
        }
        Err(err) => {
            log::error!("Failed to start journalctl: {err}");
            TOAST::notice(
                ToastStyle::Error,
                format!("Failed to run journalctl: {err}"),
            );
        }
    }
}

fn unit_source_path(unit: &UnitId) -> Option<String> {
    let record = UNITS::get(unit);
    let from_record = record.as_ref().and_then(|record| {
        record
            .runtime
            .as_ref()
            .map(|runtime| runtime.source_path.clone())
            .filter(|path| !path.is_empty())
            .or_else(|| record.file_path.clone().filter(|path| !path.is_empty()))
    });
    from_record.or_else(|| {
        systemctl::get_unit_runtime_info(GLOBAL::backend(), unit)
            .ok()
            .map(|runtime| runtime.source_path)
            .filter(|path| !path.is_empty())
    })
}

fn page_unit(unit: UnitId) {
    let backend = GLOBAL::backend();
    let source = match systemctl::cat_unit(backend, &unit) {
        Ok(source) => source,
        Err(err) => {
            log::error!("Failed to read unit file for {}: {err:#}", unit.name);
            TOAST::notice(
                ToastStyle::Error,
                format!("Failed to read {}: {err:#}", unit.name),
            );
            return;
        }
    };
    let record = UNITS::get(&unit);
    let generated = record
        .as_ref()
        .map(|record| {
            let origin = record
                .runtime
                .as_ref()
                .map(|runtime| runtime.origin)
                .filter(|origin| *origin != UnitOrigin::Unknown)
                .unwrap_or(record.origin);
            origin == UnitOrigin::Generated
        })
        .unwrap_or(false);
    let source_path = if generated {
        unit_source_path(&unit)
    } else {
        None
    };
    let styles = &GLOBAL::cfg().styles;
    let text = previewer::render_unit_source(
        &source,
        generated.then(|| source_path.as_deref().unwrap_or("(unknown)")),
        None,
        styles,
    );
    let ansi = text_to_ansi(&text);
    if let Err(err) = pager::page_text(&ansi, true) {
        log::error!("Unit pager failed: {err}");
        TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
    }
}

fn pause_on_failure(success: bool) {
    if success {
        return;
    }
    let prompt = "Press Enter to continue...";
    if let Ok(mut tty) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
    {
        let _ = writeln!(tty, "{prompt}");
        let _ = tty.flush();
        let mut line = String::new();
        let _ = BufReader::new(tty).read_line(&mut line);
    } else {
        eprintln!("{prompt}");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}

fn run_interactive_command(mut command: Command) -> std::io::Result<bool> {
    let status = command
        .stdin(tty_or_inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    Ok(status.success())
}

fn run_interactive(backend: &Backend, argv: &[String]) -> std::io::Result<bool> {
    let Some((program, args)) = argv.split_first() else {
        return Ok(true);
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = backend.interactive_host_command(program, &arg_refs);
    run_interactive_command(command)
}

fn summarize_verify(output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .collect();
    let joined = lines.join("; ");
    if joined.chars().count() > 200 {
        format!("{}…", joined.chars().take(200).collect::<String>())
    } else {
        joined
    }
}

fn refresh_after_edit(unit: &UnitId) {
    let backend = GLOBAL::backend();
    let id = unit.clone();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let fetch_id = id.clone();
        handle.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                systemctl::get_unit_runtime_info(backend, &fetch_id)
            })
            .await;
            if let Ok(Ok(info)) = result {
                GLOBAL::send_action(CystAction::ApplyRuntimeInfo(id, info));
            }
        });
    }
    GLOBAL::send_action(CystAction::RefreshSilent);
}

fn edit_unit(unit: UnitId, full: bool) {
    let cfg = GLOBAL::cfg();
    let command = build_edit_command(GLOBAL::backend(), &unit, full, &cfg.auth);
    let success = match run_interactive_command(command) {
        Ok(success) => success,
        Err(err) => {
            log::error!("Failed to launch editor for {}: {err}", unit.name);
            TOAST::notice(
                ToastStyle::Error,
                format!("Failed to launch edit for {}: {err}", unit.name),
            );
            false
        }
    };
    pause_on_failure(success);
    if !success {
        return;
    }

    if cfg.units.verify_after_edit {
        match systemctl::verify_unit(GLOBAL::backend(), &unit) {
            Ok((true, output)) if output.trim().is_empty() => {}
            Ok((true, output)) => {
                TOAST::replace(
                    ToastStyle::Warning,
                    format!("verify {}", unit.name),
                    summarize_verify(&output),
                );
            }
            Ok((false, output)) => {
                TOAST::replace(
                    ToastStyle::Error,
                    format!("verify {}", unit.name),
                    summarize_verify(&output),
                );
            }
            Err(err) => {
                TOAST::replace(
                    ToastStyle::Warning,
                    format!("verify {}", unit.name),
                    format!("unavailable ({err:#})"),
                );
            }
        }
    }

    refresh_after_edit(&unit);
}

fn run_auth_fallback(argv: Vec<Vec<String>>) {
    let mut all_ok = true;
    let backend = GLOBAL::backend();
    for command in &argv {
        match run_interactive(backend, command) {
            Ok(true) => {}
            Ok(false) => {
                all_ok = false;
                pause_on_failure(false);
                break;
            }
            Err(err) => {
                all_ok = false;
                TOAST::notice(ToastStyle::Error, format!("Command failed: {err}"));
                pause_on_failure(false);
                break;
            }
        }
    }
    if !argv.is_empty() {
        if all_ok {
            TOAST::SUSTAINED.notice(ToastStyle::Success, "Command completed");
        }
        GLOBAL::send_action(CystAction::RefreshSilent);
    }
}

fn view_source_path(unit: UnitId) {
    let Some(path) = unit_source_path(&unit) else {
        TOAST::notice(
            ToastStyle::Warning,
            format!("No source path known for {}", unit.name),
        );
        return;
    };
    let path = Path::new(&path);
    if !path.is_file() {
        TOAST::notice(
            ToastStyle::Warning,
            format!("Source path does not exist: {}", path.display()),
        );
        return;
    }
    if let Err(err) = pager::page_file(path, true) {
        log::error!("SourcePath pager failed: {err}");
        TOAST::notice(ToastStyle::Error, format!("Pager failed: {err}"));
    }
}
