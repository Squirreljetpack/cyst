//! In-process async preview pane for the unit-centric views (`unit`, `status`,
//! `logs`, `deps`, `props`, and help).
//!
//! Every view renders through `Override::Text`. Every refresh bumps a
//! generation counter so stale async work never overwrites newer content.
//! Logs render a snapshot of the unit journal; the fullscreen pager streams
//! live output directly from `journalctl`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ansi_to_tui::IntoText;
use arc_swap::ArcSwap;
use matchmaker::{
    binds::display_help,
    event::EventSender,
    message::Event,
    preview::{AppendOnly, Override, Preview},
    render::MMState,
    utils::text::scrub_text_styles,
};
use ratatui::{
    style::Style,
    text::{Line, Span, Text},
};

use crate::{
    backend::{
        Backend,
        format::{format_bytes, format_cpu_nsec, format_systemd_timestamp},
        journal::{self, JournalQuery, JournalSource},
        model::{UnitId, UnitOrigin, UnitRecord, UnitRuntimeInfo, UnitScope},
        systemctl,
    },
    config::{DefaultPriority, IniStyles, LogColorLevel, LogOrder, StyleConfig},
    tui::{
        columns::{UnitItem, state_style},
        state::{
            GLOBAL,
            units::UNITS,
            view::{JournalSourceMode, PreviewMode, VIEW},
        },
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

/// Build a journal query for one source from the live log settings.
pub fn current_journal_query(unit: &UnitId, source: JournalSourceMode) -> JournalQuery {
    let source = match source {
        JournalSourceMode::Unit => JournalSource::Unit(unit.clone()),
        JournalSourceMode::All => JournalSource::All(Some(unit.scope)),
        JournalSourceMode::Kernel => JournalSource::Kernel,
    };
    let priority = match VIEW::journal_priority() {
        DefaultPriority::All => None,
        DefaultPriority::Warning => Some("warning".to_string()),
        DefaultPriority::Err => Some("err".to_string()),
    };
    JournalQuery {
        source,
        lines: VIEW::journal_lines().unwrap_or(0),
        boot: VIEW::journal_boot().journal_value(),
        priority,
        grep: None,
        since: VIEW::journal_after().map(|age| age.journal_arg()),
        until: VIEW::journal_before().map(|age| age.journal_arg()),
    }
}

/// Live resolved keybindings for the preview pane (`Alt-h`).
pub fn help_text() -> Text<'static> {
    let binds = GLOBAL::binds_ptr().load();
    display_help(&binds, &GLOBAL::mm_cfg().help)
}

/// Highlight a `systemctl cat` unit source with INI and `# /path` header
/// coloring.
pub fn highlight_unit_source(source: &str, styles: &IniStyles) -> Text<'static> {
    let section_style: Style = styles.section.into();
    let key_style: Style = styles.key.into();
    let value_style: Style = styles.value.into();
    let comment_style: Style = styles.comment.into();
    let path_style: Style = styles.path.into();

    let mut lines = Vec::new();
    for raw in source.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            lines.push(Line::default());
            continue;
        }
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if trimmed.starts_with("# /") || trimmed.starts_with("#/") {
            lines.push(Line::from(Span::styled(line.to_string(), path_style)));
        } else if trimmed.starts_with('#') || trimmed.starts_with(';') {
            lines.push(Line::from(Span::styled(line.to_string(), comment_style)));
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let mut spans = Vec::new();
            if !indent.is_empty() {
                spans.push(Span::raw(indent.to_string()));
            }
            spans.push(Span::styled(trimmed.to_string(), section_style));
            lines.push(Line::from(spans));
        } else if let Some((key, value)) = trimmed.split_once('=') {
            let mut spans = Vec::new();
            if !indent.is_empty() {
                spans.push(Span::raw(indent.to_string()));
            }
            spans.push(Span::styled(key.to_string(), key_style));
            spans.push(Span::raw("="));
            spans.push(Span::styled(value.to_string(), value_style));
            lines.push(Line::from(spans));
        } else {
            lines.push(Line::from(line.to_string()));
        }
    }
    Text::from(lines)
}

fn template_banner(record: &UnitRecord) -> Option<String> {
    if !record.is_template {
        return None;
    }
    let ext = record.kind.ext();
    let ext = if ext.is_empty() { "service" } else { ext };
    Some(format!(
        "Template unit — Enter → Instantiate (e.g. {}param.{ext})",
        record.stem
    ))
}

/// Render a highlighted unit source, optionally with the template banner and
/// generated-unit `SourcePath` banner.
pub fn render_unit_source(
    source: &str,
    source_path: Option<&str>,
    template_banner: Option<&str>,
    styles: &StyleConfig,
) -> Text<'static> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(banner) = template_banner {
        lines.push(Line::from(Span::styled(
            banner.to_string(),
            styles.preview.banner,
        )));
        lines.push(Line::default());
    }
    if let Some(path) = source_path {
        lines.push(Line::from(Span::styled(
            format!("# SourcePath: {path}"),
            styles.ini.path,
        )));
        lines.push(Line::default());
    }
    lines.extend(highlight_unit_source(source, &styles.ini).lines);
    Text::from(lines)
}

fn error_text(message: impl Into<String>) -> Text<'static> {
    Text::from(Line::from(Span::styled(
        message.into(),
        crate::tui::styles().preview.error,
    )))
}

fn loading_text(message: &str) -> Text<'static> {
    Text::from(Line::from(Span::styled(
        message.to_string(),
        crate::tui::styles().preview.muted,
    )))
}

/// Parse terminal ANSI output into a ratatui `Text`, scrubbing explicit reset
/// styles so the preview inherits the theme.
fn ansi_text(input: &str) -> Text<'static> {
    let mut text = match input.as_bytes().into_text() {
        Ok(text) => text,
        Err(_) => Text::from(
            input
                .lines()
                .map(|line| Line::from(line.to_string()))
                .collect::<Vec<_>>(),
        ),
    };
    scrub_text_styles(&mut text);
    text
}

fn format_timestamp_or_raw(raw: &str, is_remote: bool) -> String {
    match format_systemd_timestamp(raw, is_remote) {
        Some((absolute, Some(relative))) => format!("{absolute} ({relative})"),
        Some((absolute, None)) => absolute,
        None => raw.to_string(),
    }
}

fn prop_line(label: &str, value: impl Into<String>, label_style: Style) -> Line<'static> {
    Line::from(vec![
        Span::raw("  "),
        Span::styled(format!("{label:<20}"), label_style),
        Span::raw(value.into()),
    ])
}

fn props_text(
    record: &UnitRecord,
    info: &UnitRuntimeInfo,
    styles: &StyleConfig,
    is_remote: bool,
) -> Text<'static> {
    let header_style: Style = styles.ini.section.into();
    let label_style: Style = styles.ini.key.into();
    let mut lines: Vec<Line<'static>> = Vec::new();

    let push_section =
        |lines: &mut Vec<Line<'static>>, title: &str, entries: Vec<(&str, String)>| {
            if entries.is_empty() {
                return;
            }
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::from(Span::styled(title.to_string(), header_style)));
            for (label, value) in entries {
                lines.push(prop_line(label, value, label_style));
            }
        };

    let mut provenance = Vec::new();
    if !info.fragment_path.is_empty() {
        provenance.push(("FragmentPath", info.fragment_path.clone()));
    }
    if !info.source_path.is_empty() {
        provenance.push(("SourcePath", info.source_path.clone()));
    }
    if !info.drop_in_paths.is_empty() {
        provenance.push(("DropInPaths", info.drop_in_paths.join(", ")));
    }
    provenance.push(("Origin", format!("{:?}", info.origin)));
    if let Some(preset) = info.unit_file_preset.as_deref() {
        provenance.push(("UnitFilePreset", preset.to_string()));
    }
    provenance.push((
        "Transient",
        if info.transient { "yes" } else { "no" }.to_string(),
    ));
    provenance.push((
        "NeedDaemonReload",
        if info.need_daemon_reload { "yes" } else { "no" }.to_string(),
    ));
    provenance.push((
        "CanReload",
        match info.can_reload {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unknown",
        }
        .to_string(),
    ));
    push_section(&mut lines, "Provenance", provenance);

    let mut state = Vec::new();
    if let Some(ts) = info.active_enter_timestamp.as_deref() {
        state.push(("ActiveEnter", format_timestamp_or_raw(ts, is_remote)));
    }
    if let Some(ts) = info.inactive_enter_timestamp.as_deref() {
        state.push(("InactiveEnter", format_timestamp_or_raw(ts, is_remote)));
    }
    if let Some(result) = info.result.as_deref() {
        state.push(("Result", result.to_string()));
    }
    if let Some(status) = info.exec_main_status {
        state.push(("ExecMainStatus", status.to_string()));
    }
    push_section(&mut lines, "State & Exit", state);

    let mut resources = Vec::new();
    if let Some(pid) = info.main_pid {
        resources.push(("MainPID", pid.to_string()));
    }
    if let Some(memory) = info.memory_current {
        resources.push(("MemoryCurrent", format_bytes(memory)));
    }
    if let Some(tasks) = info.tasks_current {
        resources.push(("TasksCurrent", tasks.to_string()));
    }
    if let Some(cpu) = info.cpu_usage_nsec {
        resources.push(("CPUUsage", format_cpu_nsec(cpu)));
    }
    if let Some(restarts) = info.n_restarts {
        resources.push(("NRestarts", restarts.to_string()));
    }
    push_section(&mut lines, "Resources", resources);

    let mut triggers = Vec::new();
    if !info.triggers.is_empty() {
        triggers.push(("Triggers", info.triggers.join(", ")));
    }
    if !info.triggered_by.is_empty() {
        triggers.push(("TriggeredBy", info.triggered_by.join(", ")));
    }
    if let Some(activated) = info.triggered_unit.as_deref() {
        triggers.push(("Activates", activated.to_string()));
    }
    push_section(&mut lines, "Triggers & Deps", triggers);

    match record.kind {
        crate::backend::model::UnitKind::Timer => {
            let mut timer = Vec::new();
            if let Some(next) = info.next_elapse.as_deref() {
                timer.push(("NextElapse", format_timestamp_or_raw(next, is_remote)));
            }
            if let Some(last) = info.last_trigger.as_deref() {
                timer.push(("LastTrigger", format_timestamp_or_raw(last, is_remote)));
            }
            if !info.timer_schedules.is_empty() {
                timer.push(("Schedules", info.timer_schedules.join(", ")));
            }
            if let Some(persistent) = info.persistent {
                timer.push((
                    "Persistent",
                    if persistent { "yes" } else { "no" }.to_string(),
                ));
            }
            if let Some(delay) = info.randomized_delay.as_deref() {
                timer.push(("RandomizedDelay", delay.to_string()));
            }
            if let Some(accuracy) = info.accuracy.as_deref() {
                timer.push(("Accuracy", accuracy.to_string()));
            }
            push_section(&mut lines, "Timer", timer);
        }
        crate::backend::model::UnitKind::Socket => {
            let mut socket = Vec::new();
            if !info.listen.is_empty() {
                socket.push(("Listen", info.listen.join(", ")));
            }
            if let Some(accepted) = info.n_accepted {
                socket.push(("NAccepted", accepted.to_string()));
            }
            if let Some(connections) = info.n_connections {
                socket.push(("NConnections", connections.to_string()));
            }
            push_section(&mut lines, "Socket", socket);
        }
        crate::backend::model::UnitKind::Mount | crate::backend::model::UnitKind::Automount => {
            let mut mount = Vec::new();
            if let Some(where_path) = info.where_path.as_deref() {
                mount.push(("Where", where_path.to_string()));
            }
            if let Some(what) = info.what_source.as_deref() {
                mount.push(("What", what.to_string()));
            }
            if let Some(fs_type) = info.fs_type.as_deref() {
                mount.push(("Type", fs_type.to_string()));
            }
            if let Some(options) = info.mount_options.as_deref() {
                mount.push(("Options", options.to_string()));
            }
            push_section(&mut lines, "Mount", mount);
        }
        crate::backend::model::UnitKind::Path => {
            let mut path = Vec::new();
            if !info.paths.is_empty() {
                path.push(("Paths", info.paths.join(", ")));
            }
            push_section(&mut lines, "Path", path);
        }
        _ => {}
    }

    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "No runtime properties available",
            crate::tui::styles().preview.muted,
        )));
    }
    Text::from(lines)
}

fn dep_unit_name(line: &str) -> Option<&str> {
    let token = line.split_whitespace().last()?;
    (token.contains('.') && !token.starts_with('#')).then_some(token)
}

fn dep_line(
    line: &str,
    scope: UnitScope,
    statuses: &HashMap<(UnitScope, String), Style>,
) -> Line<'static> {
    if line.trim().is_empty() {
        return Line::default();
    }
    let Some(name) = dep_unit_name(line) else {
        return Line::from(line.to_string());
    };
    let Some(idx) = line.rfind(name) else {
        return Line::from(line.to_string());
    };
    let prefix = &line[..idx];
    let suffix = &line[idx..];
    let style = statuses
        .get(&(scope, name.to_string()))
        .copied()
        .or_else(|| {
            statuses
                .iter()
                .find_map(|((_, n), style)| (n == name).then_some(*style))
        })
        .unwrap_or_default();
    Line::from(vec![
        Span::styled(prefix.to_string(), crate::tui::styles().preview.dep_prefix),
        Span::styled(suffix.to_string(), style),
    ])
}

fn deps_text(
    forward: &str,
    reverse: &str,
    scope: UnitScope,
    statuses: &HashMap<(UnitScope, String), Style>,
) -> Text<'static> {
    let preview_styles = &crate::tui::styles().preview;
    let header_style: Style = preview_styles.heading.into();
    let mut lines = Vec::new();
    for (title, body) in [
        ("Forward dependencies", forward),
        ("Reverse dependencies", reverse),
    ] {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled(title.to_string(), header_style)));
        let body_lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
        if body_lines.is_empty() {
            lines.push(Line::from(Span::styled("  (none)", preview_styles.muted)));
        } else {
            for line in body_lines {
                lines.push(dep_line(line, scope, statuses));
            }
        }
    }
    Text::from(lines)
}

fn render_unit_preview(
    backend: &Backend,
    record: &UnitRecord,
    template_banner: Option<&str>,
    styles: &StyleConfig,
) -> Text<'static> {
    let unit = &record.id;
    let unit_name = &record.id.name;
    let origin = record
        .runtime
        .as_ref()
        .map(|r| r.origin)
        .filter(|origin| *origin != UnitOrigin::Unknown)
        .unwrap_or(record.origin);
    let generated = origin == UnitOrigin::Generated;
    match systemctl::cat_unit(backend, unit) {
        Ok(source) => {
            let source_path = if generated {
                record
                    .runtime
                    .as_ref()
                    .map(|r| r.source_path.clone())
                    .filter(|path| !path.is_empty())
                    .or_else(|| {
                        systemctl::get_unit_runtime_info(backend, unit)
                            .ok()
                            .map(|info| info.source_path)
                            .filter(|path| !path.is_empty())
                    })
            } else {
                None
            };
            let shown_path = if generated {
                Some(source_path.as_deref().unwrap_or("(unknown)"))
            } else {
                None
            };
            render_unit_source(&source, shown_path, template_banner, styles)
        }
        Err(err) => error_text(format!("Failed to load unit file for {unit_name}: {err:#}")),
    }
}

fn render_status_preview(backend: &Backend, unit: &UnitId) -> Text<'static> {
    match systemctl::systemctl_status(backend, unit) {
        Ok(output) if !output.trim().is_empty() => ansi_text(&output),
        Ok(_) => error_text("systemctl status returned no output"),
        Err(err) => error_text(format!("Failed to load status: {err:#}")),
    }
}

fn render_deps_preview(
    backend: &Backend,
    record: &UnitRecord,
    styles: &StyleConfig,
) -> Text<'static> {
    let statuses = UNITS::with(|store| {
        store
            .units
            .values()
            .map(|r| ((r.id.scope, r.id.name.clone()), state_style(r, styles)))
            .collect::<HashMap<_, _>>()
    });
    let unit = &record.id;
    let forward = systemctl::list_dependencies(backend, unit, false)
        .unwrap_or_else(|err| format!("Failed to load forward dependencies: {err:#}"));
    let reverse = systemctl::list_dependencies(backend, unit, true)
        .unwrap_or_else(|err| format!("Failed to load reverse dependencies: {err:#}"));
    deps_text(&forward, &reverse, unit.scope, &statuses)
}

fn render_props_preview(
    backend: &Backend,
    record: &UnitRecord,
    styles: &StyleConfig,
    is_remote: bool,
) -> Text<'static> {
    match systemctl::get_unit_runtime_info(backend, &record.id) {
        Ok(info) => props_text(record, &info, styles, is_remote),
        Err(err) => error_text(format!("Failed to load properties: {err:#}")),
    }
}

/// Render one preview mode synchronously for the pager.
pub fn render_preview_for_pager(unit: &UnitId, mode: PreviewMode) -> Text<'static> {
    let Some(record) = UNITS::get(unit) else {
        return error_text("Unit is no longer available");
    };
    let backend = GLOBAL::backend();
    let cfg = GLOBAL::cfg();
    match mode {
        PreviewMode::Unit => {
            let banner = template_banner(&record);
            render_unit_preview(backend, &record, banner.as_deref(), &cfg.styles)
        }
        PreviewMode::Status => render_status_preview(backend, unit),
        PreviewMode::Deps => render_deps_preview(backend, &record, &cfg.styles),
        PreviewMode::Props => {
            render_props_preview(backend, &record, &cfg.styles, VIEW::is_remote())
        }
        PreviewMode::Logs => error_text("Use a logs action to page logs"),
    }
}

struct PreviewerInner {
    lines: AppendOnly<Line<'static>>,
    last_line: Arc<ArcSwap<Option<Line<'static>>>>,
    content: Arc<Mutex<Override>>,
    generation: Arc<AtomicU64>,
    event_tx: EventSender,
}

impl Drop for PreviewerInner {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// Shared preview state feeding `PickOptions::preview`.
#[derive(Clone)]
pub struct Previewer {
    inner: Arc<PreviewerInner>,
}

impl Previewer {
    pub fn new(event_tx: EventSender) -> Self {
        Self {
            inner: Arc::new(PreviewerInner {
                lines: AppendOnly::new(),
                last_line: Arc::new(ArcSwap::from_pointee(None)),
                content: Arc::new(Mutex::new(Override::None)),
                generation: Arc::new(AtomicU64::new(0)),
                event_tx,
            }),
        }
    }

    /// The widget to attach via `PickOptions::preview`.
    pub fn view(&self) -> Preview {
        Preview::new(
            self.inner.lines.clone(),
            self.inner.last_line.clone(),
            self.inner.content.clone(),
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        )
    }

    pub fn shutdown(&self) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Snapshot of the currently rendered preview content, if any.
    pub fn current_text(&self) -> Option<Text<'static>> {
        self.inner
            .content
            .lock()
            .ok()
            .and_then(|guard| match &*guard {
                Override::Text(text) => Some(text.clone()),
                _ => None,
            })
    }

    fn bump(&self) -> u64 {
        self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_current(&self, generation: u64) -> bool {
        self.inner.generation.load(Ordering::SeqCst) == generation
    }

    fn notify(&self) {
        let _ = self.inner.event_tx.send(Event::PreviewFinished);
    }

    fn apply_text(&self, generation: u64, text: Text<'static>) {
        if !self.is_current(generation) {
            return;
        }
        if let Ok(mut guard) = self.inner.content.lock() {
            *guard = Override::Text(text);
        }
        self.notify();
    }

    /// Show fixed text (help) immediately, replacing the current preview.
    pub fn show_text(&self, text: Text<'static>) {
        let _ = self.bump();
        self.inner.lines.clear();
        self.inner.last_line.store(Arc::new(None::<Line<'static>>));
        if let Ok(mut guard) = self.inner.content.lock() {
            *guard = Override::Text(text);
        }
        self.notify();
    }

    fn clear_content(&self) {
        self.inner.lines.clear();
        self.inner.last_line.store(Arc::new(None::<Line<'static>>));
        if let Ok(mut guard) = self.inner.content.lock() {
            *guard = Override::None;
        }
    }

    fn show_loading(&self, message: &str) {
        if let Ok(mut guard) = self.inner.content.lock() {
            *guard = Override::Text(loading_text(message));
        }
        self.notify();
    }

    /// Refresh the preview for the currently selected unit and view mode.
    pub fn refresh(&self, state: &mut CystState<'_>) {
        let generation = self.bump();
        self.clear_content();

        let Some(id) = state.current_raw().map(|item| item.id.clone()) else {
            if let Some(preview) = state.preview_ui.as_mut() {
                preview.config.frame.title = "preview".to_string();
            }
            self.show_loading("No unit selected");
            return;
        };
        let Some(record) = UNITS::get(&id) else {
            self.show_loading("Unit is no longer available");
            return;
        };

        let mode = VIEW::preview_mode();
        let cfg = GLOBAL::cfg();
        let styles = cfg.styles.clone();
        let is_remote = VIEW::is_remote();

        match mode {
            PreviewMode::Unit => {
                if let Some(preview) = state.preview_ui.as_mut() {
                    preview.config.frame.title = "unit".to_string();
                }
                self.show_loading("Loading unit file…");
                let banner = template_banner(&record);
                self.spawn_unit(generation, record, banner, styles);
            }
            PreviewMode::Status => {
                if let Some(preview) = state.preview_ui.as_mut() {
                    preview.config.frame.title = "status".to_string();
                }
                self.show_loading("Loading status…");
                self.spawn_status(generation, id);
            }
            PreviewMode::Logs => {
                if let Some(preview) = state.preview_ui.as_mut() {
                    preview.config.frame.title = "logs".to_string();
                }
                self.show_loading("Loading logs…");
                self.spawn_logs(generation, id);
            }
            PreviewMode::Deps => {
                if let Some(preview) = state.preview_ui.as_mut() {
                    preview.config.frame.title = "deps".to_string();
                }
                self.show_loading("Loading dependencies…");
                self.spawn_deps(generation, record, styles);
            }
            PreviewMode::Props => {
                if let Some(preview) = state.preview_ui.as_mut() {
                    preview.config.frame.title = "props".to_string();
                }
                self.show_loading("Loading properties…");
                self.spawn_props(generation, record, styles, is_remote);
            }
        }
    }

    fn spawn_status(&self, generation: u64, unit: UnitId) {
        let this = self.clone();
        let backend = GLOBAL::backend();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            this.apply_text(generation, error_text("No async runtime for preview"));
            return;
        };
        handle.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || render_status_preview(backend, &unit)).await;
            let text = match result {
                Ok(text) => text,
                Err(err) => error_text(format!("Status task failed: {err}")),
            };
            this.apply_text(generation, text);
        });
    }

    fn spawn_unit(
        &self,
        generation: u64,
        record: UnitRecord,
        template_banner: Option<String>,
        styles: StyleConfig,
    ) {
        let this = self.clone();
        let backend = GLOBAL::backend();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            this.apply_text(generation, error_text("No async runtime for preview"));
            return;
        };
        handle.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                render_unit_preview(backend, &record, template_banner.as_deref(), &styles)
            })
            .await;
            let text = match result {
                Ok(text) => text,
                Err(err) => error_text(format!("Unit preview task failed: {err}")),
            };
            this.apply_text(generation, text);
        });
    }

    fn spawn_deps(&self, generation: u64, record: UnitRecord, styles: StyleConfig) {
        let this = self.clone();
        let backend = GLOBAL::backend();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            this.apply_text(generation, error_text("No async runtime for preview"));
            return;
        };
        handle.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || render_deps_preview(backend, &record, &styles))
                    .await;
            let text = match result {
                Ok(text) => text,
                Err(err) => error_text(format!("Dependencies task failed: {err}")),
            };
            this.apply_text(generation, text);
        });
    }

    fn spawn_props(
        &self,
        generation: u64,
        record: UnitRecord,
        styles: StyleConfig,
        is_remote: bool,
    ) {
        let this = self.clone();
        let backend = GLOBAL::backend();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            this.apply_text(generation, error_text("No async runtime for preview"));
            return;
        };
        handle.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                render_props_preview(backend, &record, &styles, is_remote)
            })
            .await;
            let text = match result {
                Ok(text) => text,
                Err(err) => error_text(format!("Properties task failed: {err}")),
            };
            this.apply_text(generation, text);
        });
    }

    fn spawn_logs(&self, generation: u64, unit: UnitId) {
        let this = self.clone();
        let backend = GLOBAL::backend();
        let cfg = GLOBAL::cfg();
        let query = current_journal_query(&unit, JournalSourceMode::Unit);
        let reverse = VIEW::journal_order() == LogOrder::Newest;
        let args = journal::journal_pager_args(&query, false, reverse);
        let systemd_colors = cfg.logs.color_level == LogColorLevel::Systemd;
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            this.apply_text(generation, error_text("No async runtime for preview"));
            return;
        };
        handle.spawn(async move {
            let output = journal::journal_tokio_command(backend, &args, systemd_colors)
                .output()
                .await;
            let text = match output {
                Ok(output) => {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    if !output.status.success() && stdout.trim().is_empty() {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        let diagnostic = journal::parse_journalctl_error(stderr.trim());
                        error_text(diagnostic.message_for(backend.remote_host()))
                    } else if stdout.trim().is_empty() {
                        let diagnostic = journal::diagnose_missing_logs(backend, &unit).await;
                        Text::from(Line::from(Span::styled(
                            diagnostic.message_for(backend.remote_host()),
                            crate::tui::styles().preview.muted,
                        )))
                    } else {
                        ansi_text(&stdout)
                    }
                }
                Err(err) => error_text(format!("Failed to load logs: {err}")),
            };
            this.apply_text(generation, text);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::IniStyles;

    #[test]
    fn highlights_unit_source_headers_sections_keys_and_comments() {
        let styles = IniStyles::default();
        let source = "\
# /usr/lib/systemd/system/foo.service
[Unit]
Description=Foo daemon
# a comment
ExecStart=/usr/bin/foo --flag
";
        let text = highlight_unit_source(source, &styles);

        assert_eq!(text.lines.len(), 5);

        let path_style: Style = styles.path.into();
        assert_eq!(text.lines[0].spans[0].style, path_style);
        assert_eq!(
            text.lines[0].spans[0].content,
            "# /usr/lib/systemd/system/foo.service"
        );

        let section_style: Style = styles.section.into();
        assert_eq!(text.lines[1].spans[0].style, section_style);
        assert_eq!(text.lines[1].spans[0].content, "[Unit]");

        let key_style: Style = styles.key.into();
        let value_style: Style = styles.value.into();
        assert_eq!(text.lines[2].spans[0].style, key_style);
        assert_eq!(text.lines[2].spans[0].content, "Description");
        assert_eq!(text.lines[2].spans[1].content, "=");
        assert_eq!(text.lines[2].spans[2].style, value_style);
        assert_eq!(text.lines[2].spans[2].content, "Foo daemon");

        let comment_style: Style = styles.comment.into();
        assert_eq!(text.lines[3].spans[0].style, comment_style);
        assert_eq!(text.lines[3].spans[0].content, "# a comment");

        assert_eq!(text.lines[4].spans[0].content, "ExecStart");
        assert_eq!(text.lines[4].spans[2].content, "/usr/bin/foo --flag");
    }
}
