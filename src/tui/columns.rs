//! Unit table columns, state coloring, sort comparators, and worker injection.

use std::borrow::Cow;
use std::cell::Cell;
use std::cmp::Ordering;

use matchmaker::{
    nucleo::{Column, Worker},
    render::MMState,
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

thread_local! {
    static TYPE_COLUMN_HIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// Track whether the `type` column is hidden so the unit column can show the
/// full extension when the type column is hidden at runtime.
pub fn set_type_column_hidden(hidden: bool) {
    TYPE_COLUMN_HIDDEN.with(|cell| cell.set(hidden));
}

pub fn type_column_hidden() -> bool {
    TYPE_COLUMN_HIDDEN.with(Cell::get)
}
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span, Text},
};

use crate::{
    backend::model::{UnitId, UnitKind, UnitRecord, unescape_systemd_name},
    config::{AppConfig, KindStyles, MMConfig, StateDisplay, StyleConfig},
    tui::state::{
        store::{PendingSelections, STORE},
        units::{UNITS, hash_unit_id},
        view::SortMode,
    },
};

/// Immutable worker item carrying the fields needed by `raw_fn` without TLS,
/// plus the unit identity used to read live mutable state on render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitItem {
    pub id: UnitId,
    pub kind: UnitKind,
    pub stem: String,
    pub description: String,
    pub search_state_text: String,
}

impl UnitItem {
    pub fn from_record(record: &UnitRecord) -> Self {
        let mut parts = Vec::with_capacity(6);
        for part in [
            record.active_state.as_str(),
            record.sub_state.as_str(),
            record.enablement_state.as_deref().unwrap_or(""),
            record.load_state.as_str(),
            if record.need_daemon_reload {
                "need-reload"
            } else {
                ""
            },
            if record.is_template { "template" } else { "" },
        ] {
            if !part.is_empty() {
                parts.push(part);
            }
        }
        Self {
            id: record.id.clone(),
            kind: record.kind,
            stem: record.stem.clone(),
            description: record.description.clone(),
            search_state_text: parts.join(" ").to_ascii_lowercase(),
        }
    }
}

pub fn kind_style(kind: UnitKind, styles: &KindStyles) -> Style {
    let setting = match kind {
        UnitKind::Service => &styles.service,
        UnitKind::Timer => &styles.timer,
        UnitKind::Socket => &styles.socket,
        UnitKind::Path => &styles.path,
        UnitKind::Mount => &styles.mount,
        UnitKind::Automount => &styles.automount,
        UnitKind::Target => &styles.target,
        UnitKind::Slice => &styles.slice,
        UnitKind::Scope => &styles.scope,
        UnitKind::Device => &styles.device,
        UnitKind::Swap => &styles.swap,
        UnitKind::Other => &styles.other,
    };
    (*setting).into()
}

pub fn state_style(record: &UnitRecord, styles: &StyleConfig) -> Style {
    let states = &styles.states;
    let active = record.active_state.as_str();
    let enable = record.enablement_state.as_deref();
    let masked = active == "masked" || matches!(enable, Some("masked" | "masked-runtime"));
    if masked {
        return states.masked.into();
    }
    match active {
        "failed" => states.failed.into(),
        "active" | "active_entering" => {
            if record.sub_state == "exited" {
                states.active_exited.into()
            } else {
                states.active.into()
            }
        }
        "activating" => states.activating.into(),
        "deactivating" => states.deactivating.into(),
        "reloading" => states.reloading.into(),
        "not-found" => states.not_found.into(),
        "bad-setting" | "error" => states.error.into(),
        "inactive" => match enable {
            Some("enabled" | "enabled-runtime") => states.inactive_enabled.into(),
            _ => states.inactive_disabled.into(),
        },
        _ => states.inactive_disabled.into(),
    }
}

pub fn state_summary(record: &UnitRecord) -> (String, Style) {
    let active = record.active_state.as_str();
    let enable = record.enablement_state.as_deref();
    let masked = active == "masked" || matches!(enable, Some("masked" | "masked-runtime"));

    let mut label = if masked {
        "⊘".to_string()
    } else {
        match active {
            "failed" => "✗".to_string(),
            "active" | "active_entering" => "●".to_string(),
            "activating" | "deactivating" | "reloading" => "◐".to_string(),
            _ => "○".to_string(),
        }
    };
    if record.need_daemon_reload {
        label.push('↻');
    }
    (label, Style::default())
}

pub fn scope_label(scope: crate::backend::model::UnitScope) -> &'static str {
    match scope {
        crate::backend::model::UnitScope::System => "sys",
        crate::backend::model::UnitScope::User => "usr",
    }
}

pub fn unit_raw_name(item: &UnitItem, show_full: bool) -> Cow<'_, str> {
    if show_full {
        Cow::Owned(unescape_systemd_name(&item.id.name))
    } else {
        Cow::Borrowed(item.stem.as_str())
    }
}

/// Build the four-column worker definition.
///
/// Column order: `scope`, `unit` (default), `type` (type + state), `desc`.
pub fn build_columns(cfg: &AppConfig, mm_cfg: &MMConfig) -> Vec<Column<UnitItem, ()>> {
    let styles = cfg.styles.clone();
    let state_display = cfg.ui.state_display;
    let type_hidden = mm_cfg.render.results.hidden_columns.contains(2);
    set_type_column_hidden(type_hidden);
    let trim_extension = cfg.units.trim_extension;

    let scope_col = {
        let styles = styles.clone();
        Column::new("scope", move |item: &UnitItem, _: &()| {
            let label = scope_label(item.id.scope);
            let style: Style = match item.id.scope {
                crate::backend::model::UnitScope::System => styles.scopes.system.into(),
                crate::backend::model::UnitScope::User => styles.scopes.user.into(),
            };
            Text::from(Span::styled(label.to_string(), style))
        })
        .with_raw(|item: &UnitItem, _: &()| match item.id.scope {
            crate::backend::model::UnitScope::System => Cow::Borrowed("system sys"),
            crate::backend::model::UnitScope::User => Cow::Borrowed("user usr"),
        })
    };

    let unit_col = {
        let styles = styles.clone();
        Column::new("unit", move |item: &UnitItem, _: &()| {
            let show_full = !trim_extension || type_column_hidden();
            let name = unit_raw_name(item, show_full).into_owned();
            let mut style = Style::default();
            if state_display == StateDisplay::Color {
                style = UNITS::with_record(&item.id, |record| state_style(record, &styles))
                    .unwrap_or_default();
            }
            if item.id.is_template() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            Text::from(Span::styled(name, style))
        })
        .with_raw(move |item: &UnitItem, _: &()| {
            unit_raw_name(item, !trim_extension || type_column_hidden())
        })
    };

    let type_col = {
        let styles = styles.clone();
        Column::new("type", move |item: &UnitItem, _: &()| {
            let tag_style = kind_style(item.kind, &styles.kinds);
            let mut spans = vec![Span::styled(item.kind.short_tag().to_string(), tag_style)];
            let state = UNITS::with_record(&item.id, |record| {
                let (glyph, _) = state_summary(record);
                (
                    glyph,
                    record.need_daemon_reload,
                    state_style(record, &styles),
                )
            });
            let (glyph, need_reload, glyph_style) = state
                .unwrap_or_else(|| ("○".to_string(), false, styles.columns.missing_state.into()));
            match state_display {
                StateDisplay::Column => {
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(glyph, glyph_style));
                }
                StateDisplay::Color => {
                    if need_reload {
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled("↻", styles.columns.reload_badge));
                    }
                }
            }
            Text::from(Line::from(spans))
        })
        .with_raw(|item: &UnitItem, _: &()| {
            let ext = item.kind.ext();
            let tag = item.kind.short_tag();
            let type_part = if ext.is_empty() {
                tag.to_string()
            } else {
                format!("{ext} {tag}")
            };
            Cow::Owned(format!("{type_part} {}", item.search_state_text))
        })
    };

    let desc_col = {
        let desc_style = styles.columns.description;
        Column::new("desc", move |item: &UnitItem, _: &()| {
            Text::from(Line::from(Span::styled(
                item.description.clone(),
                desc_style,
            )))
        })
        .with_raw(|item: &UnitItem, _: &()| Cow::Borrowed(item.description.as_str()))
    };

    vec![scope_col, unit_col, type_col, desc_col]
}

/// Build the `Worker<UnitItem, ()>` with the default `unit` column (index 1).
pub fn build_worker(cfg: &AppConfig, mm_cfg: &MMConfig) -> Worker<UnitItem, ()> {
    let mut worker = Worker::new(build_columns(cfg, mm_cfg), 1);
    worker.set_stability(u32::MAX);
    worker
}

/// Toggle the stability threshold so empty queries keep the injected unit
/// order while non-empty queries rank by fuzzy score.
pub fn adjust_stability(worker: &mut Worker<UnitItem, ()>, query_empty: bool) {
    let threshold = if query_empty { u32::MAX } else { 0 };
    if worker.get_stability() != threshold {
        worker.set_stability(threshold);
    }
}

// ---------------- SORT COMPARATORS -----------------

pub fn state_sort_rank(record: &UnitRecord) -> u8 {
    let active = record.active_state.as_str();
    let masked = active == "masked"
        || matches!(
            record.enablement_state.as_deref(),
            Some("masked" | "masked-runtime")
        );
    if masked {
        return 5;
    }
    match active {
        "failed" => 0,
        "activating" | "reloading" | "deactivating" => 1,
        "active" | "active_entering" => 2,
        "inactive" => 3,
        "not-found" | "bad-setting" | "error" => 4,
        _ => 6,
    }
}

pub fn compare_records(a: &UnitRecord, b: &UnitRecord, mode: SortMode) -> Ordering {
    let name = |r: &UnitRecord| r.id.name.to_ascii_lowercase();
    match mode {
        SortMode::Kind => a
            .kind
            .sort_rank()
            .cmp(&b.kind.sort_rank())
            .then_with(|| a.id.scope.cmp(&b.id.scope))
            .then_with(|| name(a).cmp(&name(b))),
        SortMode::State => state_sort_rank(a)
            .cmp(&state_sort_rank(b))
            .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
            .then_with(|| a.id.scope.cmp(&b.id.scope))
            .then_with(|| name(a).cmp(&name(b))),
        SortMode::Alpha => name(a)
            .cmp(&name(b))
            .then_with(|| a.id.scope.cmp(&b.id.scope)),
        SortMode::Scope => {
            a.id.scope
                .cmp(&b.id.scope)
                .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
                .then_with(|| name(a).cmp(&name(b)))
        }
    }
}

pub fn sort_records(records: &mut [UnitRecord], mode: SortMode) {
    records.sort_by(|a, b| compare_records(a, b, mode));
}

// ---------------- WORKER INJECTION -----------------

/// Inject one unit item into the worker and return its stable nucleo index.
fn inject_item(worker: &mut Worker<UnitItem, ()>, item: UnitItem) -> u32 {
    let columns = worker.columns.clone();
    let injector = worker.nucleo.injector();
    injector.push(item, |item, dst| {
        for (column, text) in columns.iter().filter(|column| column.filter()).zip(dst) {
            *text = column.raw(item, &()).into();
        }
    })
}

/// Save hashed selected unit ids before a worker restart.
pub fn stash_selections(state: &mut CystState<'_>) {
    let hashes: Vec<u64> = state
        .selections()
        .iter()
        .filter_map(|&idx| state.picker_ui.worker.get_by_idx(idx))
        .map(|item| hash_unit_id(&item.id))
        .collect();
    if hashes.is_empty() {
        STORE::take::<PendingSelections>();
    } else {
        STORE::set(PendingSelections(hashes));
    }
}

/// Restore selections staged in [`STORE`] after the worker settles.
pub fn restore_pending_selections(state: &mut CystState<'_>) {
    let Some(PendingSelections(hashes)) = STORE::take::<PendingSelections>() else {
        return;
    };
    if hashes.is_empty() {
        return;
    }
    let indices = UNITS::indices_for_hashes(&hashes);
    if !indices.is_empty() {
        state.selector_mut().extend(indices);
    }
}

/// Rebuild the worker from the current [`UNITS`] / [`VIEW`] state.
pub fn repopulate(state: &mut CystState<'_>) {
    let items = UNITS::filtered_sorted_items();
    UNITS::clear_rows();
    state.worker_restart();
    for item in items {
        let id = item.id.clone();
        let idx = inject_item(&mut state.picker_ui.worker, item);
        UNITS::set_row(id, idx);
    }
}

/// Stash selections, rebuild the worker, and let `Event::Synced` restore them.
pub fn requery(state: &mut CystState<'_>) {
    stash_selections(state);
    repopulate(state);
}

/// Invalidate rendered rows for the given units after in-place state updates.
pub fn invalidate_unit_rows(state: &mut CystState<'_>, ids: &[UnitId]) {
    let indices: Vec<u32> = ids.iter().filter_map(UNITS::row_for).collect();
    if !indices.is_empty() {
        state.picker_ui.results.invalidate_rows(indices);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::model::UnitScope;

    fn item() -> UnitItem {
        UnitItem {
            id: UnitId::new("foo\\x2dbar\\x20baz.service", UnitScope::System),
            kind: UnitKind::Service,
            stem: "foo-bar baz".to_string(),
            description: "Demo".to_string(),
            search_state_text: "active running enabled loaded".to_string(),
        }
    }

    #[test]
    fn four_column_layout_contract() {
        let cfg = AppConfig::default();
        let mm_cfg = MMConfig::default();
        let columns = build_columns(&cfg, &mm_cfg);
        let names: Vec<&str> = columns.iter().map(|col| col.name.as_ref()).collect();
        assert_eq!(names, ["scope", "unit", "type", "desc"]);

        let worker = build_worker(&cfg, &mm_cfg);
        assert_eq!(worker.query.primary_column_index(), 1);

        let item = item();
        let type_raw = columns[2].raw(&item, &()).into_owned();
        assert!(type_raw.contains("service svc"));
        assert!(type_raw.contains("active running enabled loaded"));
        assert_eq!(columns[1].raw(&item, &()).as_ref(), "foo-bar baz");

        set_type_column_hidden(true);
        assert_eq!(columns[1].raw(&item, &()).as_ref(), "foo-bar baz.service");
        set_type_column_hidden(false);
    }
}
