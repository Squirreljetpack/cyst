//! Live-bound preview options toggle menu.
//!
//! The menu discovers key hints from the active resolved bind map
//! (`GLOBAL::binds_ptr()`) while always exposing the preview-mode, layout,
//! wrap, log-pager, and log-option catalog. Toggles stay open so several can be
//! applied in a row; `Enter` on a `show:` row pages that content without
//! changing the active preview mode, and opening a pager closes the menu.

use std::borrow::Cow;
use std::sync::Arc;

use arc_swap::ArcSwap;
use crossterm::event::MouseEvent;
use matchmaker::{
    Selector,
    action::Action,
    binds::ResolvedBindMap,
    config::{
        CursorSetting, FrameSetting, OverlayLayoutSettings, QueryConfig, ResultsConfig,
        RowConnectionStyle,
    },
    message::Interrupt,
    nucleo::{ColumnIndexable, ColumnOptions, Injector, Worker},
    render::MMState,
    ui::{
        Constraint, Direction, Frame, Layout, Overlay, OverlayEffect, QueryUI, Rect, ResultsUI,
        SizeHint, utils,
    },
};
use ratatui::widgets::{Clear, Paragraph, Wrap};

use crate::{
    config::{DefaultPriority, LogOrder},
    tui::{
        action::CystAction,
        columns::UnitItem,
        execute::ExecutePayload,
        overlays::{
            overlay_fallback,
            picker_mouse::{PickerMouse, PickerMouseEvent},
        },
        state::{CycleOption, GLOBAL, LogTurn, PreviewMode, STORE, TOAST, ToastStyle, VIEW},
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

const COLUMNS: [&str; 2] = ["option", "keys"];

#[derive(Debug, Clone, PartialEq)]
struct PreviewItem {
    action: Action<CystAction>,
    label: String,
    keys: Vec<String>,
    checked: bool,
    order: (u8, u8),
}

impl PreviewItem {
    fn has_checkbox(&self) -> bool {
        matches!(self.action, Action::TogglePreviewWrap | Action::ToggleWrap)
    }

    fn checkbox_suffix(&self) -> &'static str {
        if !self.has_checkbox() {
            return "";
        }
        if self.checked { " [x]" } else { " [ ]" }
    }
}

fn format_log_label(label: &str, value: impl AsRef<str>) -> String {
    format!("{label:<18}{}", value.as_ref())
}

fn log_control_label(option: CycleOption) -> String {
    match option {
        CycleOption::LogLines => format_log_label(
            "log lines:",
            VIEW::journal_lines()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unlimited".to_string()),
        ),
        CycleOption::LogAfter => format_log_label(
            "log after:",
            VIEW::journal_after()
                .map(|age| age.label())
                .unwrap_or_else(|| "all".to_string()),
        ),
        CycleOption::LogBefore => format_log_label(
            "log before:",
            VIEW::journal_before()
                .map(|age| age.label())
                .unwrap_or_else(|| "now".to_string()),
        ),
        CycleOption::LogColor => format_log_label(
            "log color:",
            if VIEW::journal_color() { "true" } else { "false" },
        ),
        _ => String::new(),
    }
}

impl ColumnIndexable for PreviewItem {
    fn get_str(&self, i: usize) -> Cow<'_, str> {
        match i {
            0 => Cow::Owned(format!("{}{}", self.label, self.checkbox_suffix())),
            1 => Cow::Owned(self.keys.join(", ")),
            _ => Cow::Borrowed(""),
        }
    }
}

fn action_catalog(action: &Action<CystAction>, layout_count: usize) -> Option<((u8, u8), String)> {
    match action {
        Action::Custom(CystAction::SetPreviewMode(mode)) => {
            if matches!(*mode, PreviewMode::Logs) {
                return None;
            }
            let sub = match mode {
                PreviewMode::Status => 0,
                PreviewMode::Deps => 1,
                PreviewMode::Props => 2,
                PreviewMode::Unit => 3,
                PreviewMode::Logs => unreachable!(),
            };
            Some(((0, sub), format!("show: {mode}")))
        }
        Action::SetPreview(Some(idx)) if (*idx as usize) < layout_count => {
            Some(((8, *idx), format!("layout: {}", idx + 1)))
        }
        Action::Custom(CystAction::ShowUnitLogs) => Some(((3, 0), "show: logs".to_string())),
        Action::Custom(CystAction::ShowAllLogs) => Some(((3, 1), "show: all logs".to_string())),
        Action::Custom(CystAction::ShowKernelLogs) => {
            Some(((3, 2), "show: kernel logs".to_string()))
        }
        Action::Custom(CystAction::CycleOption(option)) => match option {
            CycleOption::Footer => Some((
                (4, 7),
                format!("footer: {}", crate::tui::state::VIEW::footer_mode()),
            )),
            CycleOption::LogOrder => Some(((4, 0), "log order: cycle".to_string())),
            CycleOption::LogBoot => Some(((4, 1), "log boot: cycle".to_string())),
            CycleOption::LogPriority => Some(((4, 2), "log priority: cycle".to_string())),
            CycleOption::LogLines => Some(((4, 3), log_control_label(*option))),
            CycleOption::LogAfter => Some(((4, 4), log_control_label(*option))),
            CycleOption::LogBefore => Some(((4, 5), log_control_label(*option))),
            CycleOption::LogColor => Some(((4, 6), log_control_label(*option))),
        },
        Action::TogglePreviewWrap => Some(((9, 0), "wrap: preview".to_string())),
        Action::ToggleWrap => Some(((9, 1), "wrap: results".to_string())),
        _ => None,
    }
}

fn required_actions(layout_count: usize) -> Vec<Action<CystAction>> {
    let mut actions = vec![
        Action::Custom(CystAction::SetPreviewMode(PreviewMode::Unit)),
        Action::Custom(CystAction::SetPreviewMode(PreviewMode::Status)),
        Action::Custom(CystAction::SetPreviewMode(PreviewMode::Deps)),
        Action::Custom(CystAction::SetPreviewMode(PreviewMode::Props)),
    ];
    actions.extend((0..layout_count).map(|idx| Action::SetPreview(Some(idx as u8))));
    actions.extend([
        Action::TogglePreviewWrap,
        Action::ToggleWrap,
        Action::Custom(CystAction::ShowUnitLogs),
        Action::Custom(CystAction::ShowAllLogs),
        Action::Custom(CystAction::ShowKernelLogs),
        Action::Custom(CystAction::CycleOption(CycleOption::LogOrder)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogBoot)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogPriority)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogLines)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogAfter)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogBefore)),
        Action::Custom(CystAction::CycleOption(CycleOption::LogColor)),
        Action::Custom(CystAction::CycleOption(CycleOption::Footer)),
    ]);
    actions
}

fn build_items(binds: &ResolvedBindMap<CystAction>, layout_count: usize) -> Vec<PreviewItem> {
    let mut items: Vec<PreviewItem> = Vec::new();
    for (trigger, actions) in binds.iter() {
        let key = trigger.to_string();
        for action in actions.iter() {
            let Some((order, label)) = action_catalog(action, layout_count) else {
                continue;
            };
            if let Some(existing) = items.iter_mut().find(|item| item.action == *action) {
                existing.keys.push(key.clone());
            } else {
                items.push(PreviewItem {
                    action: action.clone(),
                    label,
                    keys: vec![key.clone()],
                    checked: false,
                    order,
                });
            }
        }
    }
    for action in required_actions(layout_count) {
        if items.iter().any(|item| item.action == action) {
            continue;
        }
        if let Some((order, label)) = action_catalog(&action, layout_count) {
            items.push(PreviewItem {
                action,
                label,
                keys: Vec::new(),
                checked: false,
                order,
            });
        }
    }
    for item in &mut items {
        item.keys.sort();
        item.keys.dedup();
    }
    items.sort_by(|a, b| {
        a.order
            .cmp(&b.order)
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| a.action.to_string().cmp(&b.action.to_string()))
    });
    items
}

fn refresh_items(items: &mut [PreviewItem], state: &CystState<'_>) -> bool {
    let mut changed = false;
    for item in items {
        let (label, checked) = match &item.action {
            Action::Custom(CystAction::SetPreviewMode(mode)) => (
                format!("show: {mode}"),
                VIEW::preview_mode() == *mode,
            ),
            Action::SetPreview(Some(idx)) => (
                format!("layout: {}", idx + 1),
                state
                    .preview_ui
                    .as_ref()
                    .is_some_and(|ui| ui.layout_idx() == *idx as usize),
            ),
            Action::TogglePreviewWrap => (
                "wrap: preview".to_string(),
                state.preview_ui.as_ref().is_some_and(|ui| ui.is_wrap()),
            ),
            Action::ToggleWrap => (
                "wrap: results".to_string(),
                state.picker_ui.results.is_wrap(),
            ),
            Action::Custom(CystAction::CycleOption(option)) => match option {
                CycleOption::Footer => (
                    format!(
                        "footer: {}",
                        crate::tui::state::VIEW::footer_mode()
                    ),
                    crate::tui::state::VIEW::footer_mode() != crate::config::FooterMode::Full,
                ),
                CycleOption::LogOrder => (
                    format!("log order: {}", VIEW::journal_order()),
                    VIEW::journal_order() != LogOrder::Newest,
                ),
                CycleOption::LogBoot => (
                    format!("log boot: {}", VIEW::journal_boot().label()),
                    VIEW::journal_boot() != crate::tui::state::JournalBoot::All,
                ),
                CycleOption::LogPriority => (
                    format!(
                        "log priority: {}",
                        match VIEW::journal_priority() {
                            DefaultPriority::All => "all",
                            DefaultPriority::Warning => "warn+",
                            DefaultPriority::Err => "err+",
                        }
                    ),
                    VIEW::journal_priority() != DefaultPriority::All,
                ),
                CycleOption::LogLines
                | CycleOption::LogAfter
                | CycleOption::LogBefore
                | CycleOption::LogColor => (log_control_label(*option), false),
            },
            _ => (item.label.clone(), item.checked),
        };
        if item.label != label || item.checked != checked {
            item.label = label;
            item.checked = checked;
            changed = true;
        }
    }
    changed
}

pub struct PreviewMenuOverlay {
    binds_ptr: Arc<ArcSwap<ResolvedBindMap<CystAction>>>,
    frame: FrameSetting,
    query: QueryUI,
    results: ResultsUI,
    worker: Option<Worker<PreviewItem, ()>>,
    selector: Selector,
    items: Vec<PreviewItem>,
    loaded_binds: Option<Arc<ResolvedBindMap<CystAction>>>,
    mouse: PickerMouse,
    area: Rect,
    query_dirty: bool,
}

impl PreviewMenuOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Preview".to_string();
        let query = QueryUI::new(QueryConfig {
            prompt: String::new(),
            ..Default::default()
        });
        let results_config = ResultsConfig {
            min_width_from_cols: false,
            right_align_last: true,
            multi_prefix: String::new(),
            default_prefix: String::new(),
            row_connection: RowConnectionStyle::Full,
            ..Default::default()
        };
        Self {
            binds_ptr: GLOBAL::binds_ptr(),
            frame,
            query,
            results: ResultsUI::new(results_config),
            worker: None,
            selector: Selector::new(),
            items: Vec::new(),
            loaded_binds: None,
            mouse: PickerMouse::default(),
            area: Rect::default(),
            query_dirty: true,
        }
    }

    fn inner_chunks(&self, inner: Rect) -> [Rect; 2] {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(self.query.height()), Constraint::Fill(1)])
            .split(inner);
        [chunks[0], chunks[1]]
    }

    fn make_worker() -> Worker<PreviewItem, ()> {
        let mut worker = Worker::new_indexable(COLUMNS, None);
        worker.set_column_options(1, ColumnOptions::Optional | ColumnOptions::OrUseDefault);
        worker.set_stability(1);
        worker
    }

    fn rebuild_worker(&mut self, preserve_cursor: bool) {
        let cursor = if preserve_cursor {
            self.results.index()
        } else {
            0
        };
        let first_init = self.worker.is_none();
        let mut worker = Self::make_worker();
        let _ = worker.injector().extend(self.items.iter().cloned());
        if first_init {
            self.results.init(&mut worker);
        }
        self.results.invalidate_widths();
        self.results.cursor_jump(cursor);
        self.worker = Some(worker);
        self.query_dirty = true;
        self.results.set_dirty();
    }

    fn reload_items(&mut self, state: &CystState<'_>, preserve_cursor: bool) -> bool {
        let binds = self.binds_ptr.load_full();
        let binds_changed = self
            .loaded_binds
            .as_ref()
            .is_none_or(|loaded| !Arc::ptr_eq(loaded, &binds));
        let mut changed = false;
        if binds_changed {
            let layout_count = GLOBAL::mm_cfg().render.preview.layout.len();
            self.items = build_items(&binds, layout_count);
            self.loaded_binds = Some(binds);
            changed = true;
        }
        changed |= refresh_items(&mut self.items, state);
        if changed || self.worker.is_none() {
            self.rebuild_worker(preserve_cursor);
            return true;
        }
        false
    }

    fn activate_current(&mut self, state: &mut CystState<'_>, turn: LogTurn) -> OverlayEffect {
        let Some((_, item)) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.get_nth_indexed(self.results.index()))
        else {
            return OverlayEffect::None;
        };
        let action = item.action.clone();
        match &action {
            Action::Custom(CystAction::CycleOption(option)) => {
                if turn == LogTurn::Prev {
                    STORE::set(LogTurn::Prev);
                }
                GLOBAL::send_action(CystAction::CycleOption(*option));
                OverlayEffect::None
            }
            Action::Custom(CystAction::SetPreviewMode(mode)) => {
                if turn != LogTurn::Next {
                    return OverlayEffect::None;
                }
                let Some(unit) = state.current_raw().map(|item| item.id.clone()) else {
                    TOAST::notice(ToastStyle::Warning, "No unit selected");
                    return OverlayEffect::None;
                };
                STORE::set(ExecutePayload::preview(unit, *mode));
                state.set_interrupt(Interrupt::Execute, String::new());
                OverlayEffect::Disable
            }
            _ => {
                if turn != LogTurn::Next {
                    return OverlayEffect::None;
                }
                let closes = matches!(
                    &action,
                    Action::Custom(
                        CystAction::ShowUnitLogs
                            | CystAction::ShowAllLogs
                            | CystAction::ShowKernelLogs
                            | CystAction::ShowPreview
                    )
                );
                GLOBAL::send_action(action);
                if closes {
                    OverlayEffect::Disable
                } else {
                    OverlayEffect::None
                }
            }
        }
    }
}

impl Overlay<CystAction, UnitItem, ()> for PreviewMenuOverlay {
    fn on_enable(&mut self, _area: &Rect, state: &mut CystState<'_>) {
        self.query.clear();
        self.worker = None;
        self.loaded_binds = None;
        self.mouse.reset();
        self.reload_items(state, false);
    }

    fn on_disable(&mut self) {
        self.query.clear();
        self.worker = None;
        self.mouse.reset();
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, state: &mut CystState<'_>) -> OverlayEffect {
        let inner = self.frame.inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);
        match self.mouse.handle(
            mouse,
            self.area,
            Some(input),
            results,
            Some(&mut self.query),
            &mut self.results,
        ) {
            PickerMouseEvent::Effect(effect) => effect,
            PickerMouseEvent::Accept => self.activate_current(state, LogTurn::Next),
        }
    }

    fn handle_input(&mut self, c: char, _state: &mut CystState<'_>) -> OverlayEffect {
        self.query.push_char(c);
        self.query_dirty = true;
        self.results.set_dirty();
        OverlayEffect::None
    }

    fn handle_action(
        &mut self,
        action: &Action<CystAction>,
        state: &mut CystState<'_>,
    ) -> OverlayEffect {
        match action {
            Action::Up(n) => {
                for _ in 0..*n {
                    self.results.cursor_prev();
                }
                return OverlayEffect::None;
            }
            Action::Down(n) => {
                for _ in 0..*n {
                    self.results.cursor_next();
                }
                return OverlayEffect::None;
            }
            Action::Accept => return self.activate_current(state, LogTurn::Next),
            Action::Custom(CystAction::AcceptBackward) => {
                return self.activate_current(state, LogTurn::Prev);
            }
            Action::Quit(_) | Action::Custom(CystAction::PreviewMenu) => {
                return OverlayEffect::Disable;
            }
            Action::ClearQuery => self.query.clear(),
            Action::NextPreview
            | Action::PrevPreview
            | Action::SetPreview(_)
            | Action::TogglePreviewWrap
            | Action::ToggleWrap => return OverlayEffect::Passthrough,
            Action::Custom(
                CystAction::SetPreviewMode(_)
                | CystAction::ShowUnitLogs
                | CystAction::ShowAllLogs
                | CystAction::ShowKernelLogs
                | CystAction::ShowPreview
                | CystAction::CycleOption(..),
            ) => return OverlayEffect::Passthrough,
            Action::SetQuery(context) => self.query.set(context.clone(), u16::MAX),
            Action::InsertQuery(context) => self.query.insert_str(context),
            Action::ForwardChar => self.query.forward_char(),
            Action::BackwardChar => self.query.backward_char(),
            Action::ForwardWord => self.query.forward_word(),
            Action::BackwardWord => self.query.backward_word(),
            Action::DeleteChar => self.query.delete(),
            Action::DeleteWord => self.query.delete_word(),
            Action::DeleteLineStart => self.query.delete_line_start(),
            Action::DeleteLineEnd => self.query.delete_line_end(),
            Action::ClearQueryRight => self.query.delete_line_end(),
            Action::ClearQueryLeft => self.query.delete_line_start(),
            _ => return overlay_fallback(action),
        }
        if matches!(
            action,
            Action::SetQuery(_)
                | Action::InsertQuery(_)
                | Action::ClearQuery
                | Action::DeleteChar
                | Action::DeleteWord
                | Action::DeleteLineStart
                | Action::DeleteLineEnd
                | Action::ClearQueryRight
                | Action::ClearQueryLeft
        ) {
            self.query_dirty = true;
            self.results.set_dirty();
        }
        OverlayEffect::None
    }

    fn area(&mut self, ui_area: &Rect, layout: &OverlayLayoutSettings) {
        let rows = self.items.len().max(1) as u16;
        let height = (rows + self.query.height() + self.frame.height())
            .min(ui_area.height.saturating_sub(2));
        let width = 46u16.min(ui_area.width.saturating_sub(2));
        self.area = utils::default_area(
            [
                SizeHint {
                    adaptive_percentage: &[],
                    min: width,
                    max: width,
                },
                SizeHint {
                    adaptive_percentage: &[],
                    min: height,
                    max: height,
                },
            ],
            layout,
            ui_area,
        );

        let inner = self.frame.inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);
        self.query.update_width(input.width);

        let old = (self.results.width(), self.results.height());
        self.results.update_dimensions(results, None);
        if (self.results.width(), self.results.height()) != old {
            self.results.invalidate_widths();
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        frame.render_widget(Clear, self.area);
        frame.render_widget(self.frame.as_block(), self.area);
        let inner = self.frame.inner_of(self.area);
        let [input, results] = self.inner_chunks(inner);

        let p = self.query.cursor_offset(&input);
        if let CursorSetting::Default = self.query.config.cursor {
            frame.set_cursor_position(p);
        }
        frame.render_widget(self.query.make_input(), input);

        if self.items.is_empty() {
            frame.render_widget(
                Paragraph::new("No preview actions")
                    .alignment(ratatui::layout::Alignment::Center)
                    .wrap(Wrap { trim: true }),
                results,
            );
            return;
        }

        let Some(worker) = self.worker.as_mut() else {
            return;
        };
        if self.query_dirty {
            worker.find(&self.query.input());
            self.query_dirty = false;
        }
        let cursor_byte = self.query.byte_index(self.query.cursor() as usize);
        self.results
            .update_active_column(worker.query.active_column_index(cursor_byte));
        self.results
            .update_table(worker, &self.selector, &mut matchmaker::matcher::matcher());
        self.results.render(frame, results, None);
    }

    fn post_render(&mut self, state: &mut CystState<'_>) {
        self.reload_items(state, true);
    }
}
