//! Full-width type-aware unit details footer.

use std::time::Duration;

use matchmaker::render::MMState;
use ratatui::{
    style::Style,
    text::{Line, Span, Text},
};

use crate::{
    backend::{
        format::{format_bytes, format_cpu_nsec, format_systemd_timestamp},
        model::{UnitKind, UnitRecord, UnitRuntimeInfo, unescape_systemd_name},
        systemctl::get_unit_runtime_info,
    },
    config::FooterMode,
    tui::{
        action::CystAction,
        columns::UnitItem,
        state::{GLOBAL, TOAST, units::UNITS, view::VIEW},
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

fn dim() -> Style {
    crate::tui::styles().footer.muted.into()
}

fn label_style() -> Style {
    crate::tui::styles().footer.label.into()
}

fn push_joined(spans: &mut Vec<Span<'static>>, parts: Vec<Vec<Span<'static>>>) {
    for (idx, part) in parts.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" · ", dim()));
        }
        spans.extend(part);
    }
}

fn part(label: &'static str, value: impl Into<String>) -> Vec<Span<'static>> {
    vec![
        Span::styled(format!("{label}: "), label_style()),
        Span::raw(value.into()),
    ]
}

fn resource(label: &'static str, value: impl Into<String>) -> Vec<Span<'static>> {
    vec![
        Span::styled(format!("{label} "), label_style()),
        Span::raw(value.into()),
    ]
}

fn timestamp_part(label: &'static str, raw: &str, is_remote: bool) -> Vec<Span<'static>> {
    match format_systemd_timestamp(raw, is_remote) {
        Some((absolute, Some(relative))) => part(label, format!("{absolute} ({relative})")),
        Some((absolute, None)) => part(label, absolute),
        None => part(label, raw),
    }
}

fn file_path<'a>(record: &'a UnitRecord, runtime: Option<&'a UnitRuntimeInfo>) -> Option<&'a str> {
    if let Some(runtime) = runtime {
        if !runtime.fragment_path.is_empty() {
            return Some(runtime.fragment_path.as_str());
        }
        if !runtime.source_path.is_empty() {
            return Some(runtime.source_path.as_str());
        }
    }
    record.file_path.as_deref()
}

fn kind_summary(
    record: &UnitRecord,
    runtime: Option<&UnitRuntimeInfo>,
    is_remote: bool,
    file: Option<&str>,
) -> Vec<Vec<Span<'static>>> {
    let mut parts: Vec<Vec<Span<'static>>> = Vec::new();

    if record.is_template {
        let ext = record.kind.ext();
        let example = format!(
            "{}param.{}",
            record.stem,
            if ext.is_empty() { "service" } else { ext }
        );
        parts.push(vec![
            Span::raw("Template"),
            Span::styled(format!(" — Enter to instantiate (e.g. {example})"), dim()),
        ]);
        if let Some(file) = file {
            parts.push(part("File", file));
        }
        return parts;
    }

    match record.kind {
        UnitKind::Service => {
            if record.active_state == "failed"
                && let Some(runtime) = runtime
                && let Some(result) = runtime.result.as_deref()
            {
                let status = runtime
                    .exec_main_status
                    .map(|code| format!(" (status={code})"))
                    .unwrap_or_default();
                parts.push(part("Result", format!("{result}{status}")));
            }
            if let Some(runtime) = runtime {
                let mut resources = Vec::new();
                if let Some(pid) = runtime.main_pid {
                    resources.push(resource("PID", pid.to_string()));
                }
                if let Some(memory) = runtime.memory_current {
                    resources.push(resource("Mem", format_bytes(memory)));
                }
                if let Some(cpu) = runtime.cpu_usage_nsec {
                    resources.push(resource("CPU", format_cpu_nsec(cpu)));
                }
                if let Some(tasks) = runtime.tasks_current {
                    resources.push(resource("Tasks", tasks.to_string()));
                }
                if let Some(restarts) = runtime.n_restarts.filter(|restarts| *restarts > 0) {
                    resources.push(resource("Restarts", restarts.to_string()));
                }
                parts.extend(resources);
                if !runtime.triggered_by.is_empty() {
                    parts.push(part("TriggeredBy", runtime.triggered_by.join(", ")));
                }
            }
            if let Some(file) = file {
                parts.push(part("File", file));
            }
        }
        UnitKind::Timer => {
            if let Some(runtime) = runtime {
                if let Some(next) = runtime.next_elapse.as_deref() {
                    parts.push(timestamp_part("Next", next, is_remote));
                }
                if let Some(last) = runtime.last_trigger.as_deref() {
                    parts.push(timestamp_part("Last", last, is_remote));
                }
                if let Some(activates) = runtime.triggered_unit.as_deref() {
                    parts.push(part("Activates", activates));
                }
                if !runtime.timer_schedules.is_empty() {
                    parts.push(part("Schedule", runtime.timer_schedules.join(", ")));
                }
            }
            if parts.is_empty()
                && let Some(file) = file
            {
                parts.push(part("File", file));
            }
        }
        UnitKind::Socket => {
            if let Some(runtime) = runtime {
                if !runtime.listen.is_empty() {
                    parts.push(part("Listen", runtime.listen.join(", ")));
                }
                if let Some(accepted) = runtime.n_accepted {
                    parts.push(part("Accepted", accepted.to_string()));
                }
                if let Some(connected) = runtime.n_connections {
                    parts.push(part("Connected", connected.to_string()));
                }
                if !runtime.triggers.is_empty() {
                    parts.push(part("Triggers", runtime.triggers.join(", ")));
                }
            }
            if parts.is_empty()
                && let Some(file) = file
            {
                parts.push(part("File", file));
            }
        }
        UnitKind::Mount | UnitKind::Automount => {
            if let Some(runtime) = runtime {
                if let Some(where_path) = runtime.where_path.as_deref() {
                    parts.push(part("Where", where_path));
                }
                if let Some(what) = runtime.what_source.as_deref() {
                    let what = match runtime.fs_type.as_deref() {
                        Some(fs) if !fs.is_empty() => format!("{what} ({fs})"),
                        _ => what.to_string(),
                    };
                    parts.push(part("What", what));
                }
            }
            if parts.is_empty()
                && let Some(file) = file
            {
                parts.push(part("File", file));
            }
        }
        UnitKind::Path => {
            if let Some(runtime) = runtime {
                if !runtime.paths.is_empty() {
                    parts.push(part("Watch", runtime.paths.join(", ")));
                }
                if !runtime.triggers.is_empty() {
                    parts.push(part("Triggers", runtime.triggers.join(", ")));
                }
            }
            if parts.is_empty()
                && let Some(file) = file
            {
                parts.push(part("File", file));
            }
        }
        _ => {
            if let Some(file) = file {
                parts.push(part("File", file));
            }
        }
    }

    parts
}

fn host_span() -> Span<'static> {
    let host = format!("[{}]", VIEW::host_label());
    let style: Style = if VIEW::is_remote() {
        GLOBAL::cfg().styles.remote_border.into()
    } else {
        crate::tui::styles().toast.host.into()
    };
    Span::styled(host, style)
}

pub fn build_footer_lines(record: &UnitRecord, mode: FooterMode, width: u16) -> Vec<Line<'static>> {
    if mode == FooterMode::Hidden {
        return Vec::new();
    }

    let runtime = record.runtime.as_ref();
    let is_remote = VIEW::is_remote();
    let scope = match record.id.scope {
        crate::backend::model::UnitScope::System => "system",
        crate::backend::model::UnitScope::User => "user",
    };

    // Line 1: unit identity, scope, description, and abnormal badges.
    let mut line1 = vec![Span::raw(unescape_systemd_name(&record.id.name))];
    line1.push(Span::raw(" "));
    line1.push(Span::styled(format!("({scope})"), dim()));
    if !record.description.is_empty() {
        line1.push(Span::styled(" — ", dim()));
        line1.push(Span::raw(record.description.clone()));
    }
    let need_reload = record.need_daemon_reload || runtime.is_some_and(|r| r.need_daemon_reload);
    if need_reload {
        line1.push(Span::raw(" "));
        line1.push(Span::styled("[reload]", crate::tui::styles().footer.reload));
    }
    if record.active_state == "failed" {
        line1.push(Span::raw(" "));
        line1.push(Span::styled("[failed]", crate::tui::styles().footer.failed));
    }
    let host = host_span();
    let left_width = Line::from(line1.clone()).width();
    let host_width = host.width();
    let padding = usize::from(width)
        .saturating_sub(left_width + host_width)
        .max(1);
    line1.push(Span::raw(" ".repeat(padding)));
    line1.push(host);

    if mode == FooterMode::Compact {
        return vec![Line::from(line1)];
    }

    // Line 2: state, enablement, and a concise kind/resource summary.
    let mut parts: Vec<Vec<Span<'static>>> = Vec::new();

    let state = if record.sub_state.is_empty() {
        record.active_state.as_str()
    } else {
        record.sub_state.as_str()
    };
    let mut state_part = vec![Span::raw(state.to_string())];
    let timestamp = if record.active_state == "active" {
        runtime.and_then(|r| r.active_enter_timestamp.as_deref())
    } else {
        runtime
            .and_then(|r| r.inactive_enter_timestamp.as_deref())
            .or_else(|| runtime.and_then(|r| r.active_enter_timestamp.as_deref()))
    };
    if let Some(timestamp) = timestamp
        && let Some((absolute, relative)) = format_systemd_timestamp(timestamp, is_remote)
    {
        state_part.push(Span::styled(" since ", label_style()));
        state_part.push(Span::raw(absolute));
        if let Some(relative) = relative {
            state_part.push(Span::styled(format!(" ({relative})"), dim()));
        }
    }
    parts.push(state_part);

    let enablement = record.enablement_state.as_deref().unwrap_or("unknown");
    parts.push(vec![Span::raw(enablement.to_string())]);

    let file = file_path(record, runtime);
    parts.extend(kind_summary(record, runtime, is_remote, file));

    let mut line2 = Vec::new();
    push_joined(&mut line2, parts);

    vec![Line::from(line1), Line::from(line2)]
}

pub fn footer_text(record: &UnitRecord, mode: FooterMode, width: u16) -> Text<'static> {
    Text::from(build_footer_lines(record, mode, width))
}

/// Update the unit info toast immediately from cached state (no network/process calls).
pub fn update_footer(state: &mut CystState<'_>) {
    if !VIEW::toast_auto_refresh() {
        return;
    }
    let mode = VIEW::footer_mode();
    if mode == FooterMode::Hidden {
        TOAST::clear_info();
        return;
    }
    let id = state.current_raw().map(|item| item.id.clone());
    let Some(id) = id else {
        TOAST::clear_info();
        return;
    };
    let Some(record) = UNITS::get(&id) else {
        TOAST::clear_info();
        return;
    };
    let ui_width = state.ui_size()[0];
    let frame_w = GLOBAL::mm_cfg().render.toast.frame.width();
    TOAST::set_info(build_footer_lines(
        &record,
        mode,
        ui_width.saturating_sub(frame_w),
    ));
}

/// Update the footer instantly and schedule a debounced runtime-info fetch.
pub fn on_cursor_change(state: &mut CystState<'_>, fetch_runtime: bool) {
    if !VIEW::toast_auto_refresh() {
        VIEW::cancel_runtime_fetch();
        return;
    }
    update_footer(state);

    let Some(id) = state.current_raw().map(|item| item.id.clone()) else {
        VIEW::cancel_runtime_fetch();
        return;
    };
    if VIEW::footer_mode() == FooterMode::Hidden || !fetch_runtime {
        VIEW::cancel_runtime_fetch();
        return;
    }

    let generation = VIEW::begin_runtime_fetch(id.clone());
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let backend = GLOBAL::backend();
    let task = handle.spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let fetch_id = id.clone();
        let info =
            tokio::task::spawn_blocking(move || get_unit_runtime_info(backend, &fetch_id)).await;
        match info {
            Ok(Ok(info)) => {
                GLOBAL::send_action(CystAction::ApplyRuntimeInfo(id, info));
            }
            Ok(Err(err)) => log::debug!("Failed to fetch runtime info for {id:?}: {err:#}"),
            Err(err) => log::debug!("Runtime info task for {id:?} failed: {err}"),
        }
    });
    VIEW::set_runtime_fetch_abort(generation, task.abort_handle());
}
