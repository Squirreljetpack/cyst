//! Unified fuzzy + single-key action menu, dynamically gated by the live
//! cursor/multi-selection unit state.

use std::borrow::Cow;
use std::collections::HashSet;

use crossterm::event::MouseEvent;
use matchmaker::{
    Selector,
    action::Action,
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
use ratatui::{
    text::{Span, Text},
    widgets::{Clear, Paragraph, Wrap},
};

use crate::{
    backend::{
        auth::UnitOp,
        model::{UnitId, UnitOrigin, UnitRecord, UnitScope},
    },
    clipboard,
    config::AuthConfig,
    tui::{
        action::CystAction,
        columns::UnitItem,
        execute::{ExecuteAction, ExecutePayload},
        mutations,
        overlays::{
            OverlayId,
            confirm::ConfirmPrompt,
            overlay_fallback,
            picker_mouse::{PickerMouse, PickerMouseEvent},
            prompt::template_prompt,
        },
        state::{
            GLOBAL, JournalSourceMode, MenuActionContext, STORE, TOAST, ToastStyle, UNITS, VIEW,
        },
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

const COLUMNS: [&str; 2] = ["action", "key"];

#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuCommand {
    Op(UnitOp),
    KillMenu,
    StartRelated(String),
    JumpRelated,
    EditOverride,
    EditFull,
    ViewSourcePath,
    PageLogs,
    PageUnit,
    VerifyUnit,
    CopyUnitName,
    CopyFilePath,
    InstantiateTemplate,
    DaemonReload,
    ResetAllFailed,
    FilterMenu,
    OpenKernelLogs,
    OpenAllJournal,
    ToggleScope,
    CycleSort,
}

#[derive(Debug, Clone)]
struct MenuEntry {
    label: String,
    hotkey: char,
    command: MenuCommand,
}

impl ColumnIndexable for MenuEntry {
    fn get_str(&self, i: usize) -> Cow<'_, str> {
        match i {
            0 => Cow::Borrowed(self.label.as_str()),
            1 => Cow::Owned(self.hotkey.to_ascii_uppercase().to_string()),
            _ => Cow::Borrowed(""),
        }
    }

    fn get_text(&self, i: usize) -> Text<'_> {
        match i {
            0 => Text::from(self.label.clone()),
            1 => Text::from(Span::styled(
                self.hotkey.to_ascii_uppercase().to_string(),
                crate::tui::styles().overlay.action_key,
            )),
            _ => Text::default(),
        }
    }
}

fn is_masked(record: &UnitRecord) -> bool {
    record.active_state == "masked"
        || matches!(
            record.enablement_state.as_deref(),
            Some("masked" | "masked-runtime")
        )
}

fn is_active_like(record: &UnitRecord) -> bool {
    matches!(
        record.active_state.as_str(),
        "active" | "active_entering" | "activating" | "reloading"
    )
}

fn effective_origin(record: &UnitRecord) -> UnitOrigin {
    record
        .runtime
        .as_ref()
        .map(|runtime| runtime.origin)
        .filter(|origin| *origin != UnitOrigin::Unknown)
        .unwrap_or(record.origin)
}

fn related_unit(record: &UnitRecord) -> Option<String> {
    let runtime = record.runtime.as_ref()?;
    runtime
        .triggered_unit
        .clone()
        .or_else(|| runtime.triggers.first().cloned())
        .or_else(|| runtime.triggered_by.first().cloned())
}

fn has_overrides(record: &UnitRecord) -> bool {
    record
        .runtime
        .as_ref()
        .is_some_and(|runtime| !runtime.drop_in_paths.is_empty())
        || matches!(
            effective_origin(record),
            UnitOrigin::Local | UnitOrigin::User
        )
}

struct EntryBuilder {
    entries: Vec<MenuEntry>,
    used_hotkeys: HashSet<char>,
}

impl EntryBuilder {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            used_hotkeys: HashSet::new(),
        }
    }

    fn push(&mut self, label: impl Into<String>, preferred: char, command: MenuCommand) {
        let label = label.into();
        let desired = preferred.to_ascii_lowercase();
        let hotkey = if self.used_hotkeys.insert(desired) {
            desired
        } else {
            label
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .chain("abcdefghijklmnopqrstuvwxyz0123456789".chars())
                .find(|c| self.used_hotkeys.insert(*c))
                .unwrap_or('?')
        };
        self.entries.push(MenuEntry {
            label,
            hotkey,
            command,
        });
    }
}

fn build_entries(state: &CystState<'_>) -> Vec<MenuEntry> {
    let targets: Vec<UnitId> = state.map_selected_to_vec(|_, item| item.id.clone());
    let records: Vec<UnitRecord> = targets.iter().filter_map(UNITS::get).collect();
    let actionable: Vec<&UnitRecord> = records
        .iter()
        .filter(|record| !record.is_template)
        .collect();
    let has_actionable = !actionable.is_empty();
    let has_targets = !targets.is_empty();

    let any_not_active = actionable
        .iter()
        .any(|record| !is_active_like(record) && !is_masked(record));
    let any_active = actionable.iter().any(|record| is_active_like(record));
    let any_restartable = actionable
        .iter()
        .any(|record| is_active_like(record) || record.active_state == "failed");
    let any_can_reload = records
        .iter()
        .any(|record| record.runtime.as_ref().and_then(|r| r.can_reload) == Some(true));
    let any_failed = actionable
        .iter()
        .any(|record| record.active_state == "failed");
    let any_unmasked = actionable.iter().any(|record| !is_masked(record));
    let any_masked = actionable.iter().any(|record| is_masked(record));
    let any_enabled = actionable.iter().any(|record| {
        matches!(
            record.enablement_state.as_deref(),
            Some("enabled" | "enabled-runtime")
        )
    });
    let any_not_enabled = actionable.iter().any(|record| {
        !matches!(
            record.enablement_state.as_deref(),
            Some("enabled" | "enabled-runtime")
        )
    });
    let any_enablement_known = actionable
        .iter()
        .any(|record| record.enablement_state.is_some());

    let first_record = records.first();
    let single = records.len() == 1;
    let related = first_record.and_then(related_unit);
    let template = single
        .then_some(first_record)
        .flatten()
        .filter(|record| record.is_template)
        .map(|record| record.id.clone());

    let mut b = EntryBuilder::new();

    // Lifecycle
    if any_not_active {
        b.push("Start", 's', MenuCommand::Op(UnitOp::Start));
    }
    if any_active {
        b.push("Stop", 'x', MenuCommand::Op(UnitOp::Stop));
    }
    if any_restartable {
        b.push(
            "Restart",
            'r',
            MenuCommand::Op(UnitOp::Restart {
                force_reload: false,
            }),
        );
    }
    if any_can_reload {
        b.push("Reload", 'l', MenuCommand::Op(UnitOp::Reload));
    }
    if any_active {
        b.push("Kill…", 'k', MenuCommand::KillMenu);
    }
    if any_failed {
        b.push("Reset failed", 'f', MenuCommand::Op(UnitOp::ResetFailed));
    }

    // Enablement
    if any_not_enabled {
        b.push(
            "Enable",
            'e',
            MenuCommand::Op(UnitOp::Enable {
                now: false,
                runtime: false,
            }),
        );
        b.push(
            "Enable --now",
            'n',
            MenuCommand::Op(UnitOp::Enable {
                now: true,
                runtime: false,
            }),
        );
    }
    if any_enabled {
        b.push(
            "Disable",
            'd',
            MenuCommand::Op(UnitOp::Disable {
                now: false,
                runtime: false,
            }),
        );
        b.push(
            "Disable --now",
            'w',
            MenuCommand::Op(UnitOp::Disable {
                now: true,
                runtime: false,
            }),
        );
    }
    if any_unmasked {
        b.push(
            "Mask",
            'm',
            MenuCommand::Op(UnitOp::Mask {
                now: false,
                runtime: false,
            }),
        );
        b.push(
            "Mask --now",
            'b',
            MenuCommand::Op(UnitOp::Mask {
                now: true,
                runtime: false,
            }),
        );
    }
    if any_masked {
        b.push(
            "Unmask",
            'u',
            MenuCommand::Op(UnitOp::Unmask {
                now: false,
                runtime: false,
            }),
        );
    }
    if any_enablement_known && any_unmasked {
        b.push("Reenable", 'g', MenuCommand::Op(UnitOp::Reenable));
    }
    if has_actionable {
        b.push("Preset", 't', MenuCommand::Op(UnitOp::Preset));
    }

    // Related
    if let Some(related) = related.clone() {
        b.push(
            format!("Start {related} now"),
            'a',
            MenuCommand::StartRelated(related.clone()),
        );
        b.push("Jump to related", 'j', MenuCommand::JumpRelated);
    }

    // Files & Logs
    if let Some(record) = single.then_some(first_record).flatten() {
        if !record.is_template {
            b.push("Edit drop-in", 'i', MenuCommand::EditOverride);
            b.push("Edit full", 'h', MenuCommand::EditFull);
            if has_overrides(record) {
                b.push("Revert overrides", 'v', MenuCommand::Op(UnitOp::Revert));
            }
            if effective_origin(record) == UnitOrigin::Generated {
                b.push("View SourcePath", 'y', MenuCommand::ViewSourcePath);
            }
        }
        b.push("Open unit in pager", 'o', MenuCommand::PageUnit);
        b.push("Verify unit", 'p', MenuCommand::VerifyUnit);
    }
    if has_targets {
        b.push("Open logs in pager", 'c', MenuCommand::PageLogs);
        b.push("Copy unit name", 'z', MenuCommand::CopyUnitName);
        b.push("Copy file path", '0', MenuCommand::CopyFilePath);
    }

    // Template
    if template.is_some() {
        b.push(
            "Instantiate template…",
            'q',
            MenuCommand::InstantiateTemplate,
        );
    }

    // Manager
    b.push("Daemon reload", 'D', MenuCommand::DaemonReload);
    b.push("Reset all failed", 'R', MenuCommand::ResetAllFailed);
    b.push("Filter units…", 'F', MenuCommand::FilterMenu);
    b.push("Open kernel logs", 'K', MenuCommand::OpenKernelLogs);
    b.push("Open all-units journal", 'J', MenuCommand::OpenAllJournal);
    b.push("Toggle scope", 'T', MenuCommand::ToggleScope);
    b.push("Cycle sort", 'C', MenuCommand::CycleSort);

    b.entries
}

fn needs_confirmation(cfg: &AuthConfig, op: &UnitOp, targets: &[UnitId]) -> bool {
    if !cfg.confirm_destructive {
        return false;
    }
    if matches!(op, UnitOp::Kill { signal } if signal == "SIGKILL") {
        return true;
    }
    if matches!(op, UnitOp::Mask { .. } | UnitOp::Revert) {
        return true;
    }
    targets.len() > 1
        && matches!(
            op,
            UnitOp::Stop
                | UnitOp::Disable { .. }
                | UnitOp::Restart { .. }
                | UnitOp::Kill { .. }
                | UnitOp::Revert
                | UnitOp::Preset
        )
}

fn op_title(op: &UnitOp, targets: &[UnitId]) -> String {
    let verb = match op {
        UnitOp::Start => "Start",
        UnitOp::Stop => "Stop",
        UnitOp::Restart { .. } => "Restart",
        UnitOp::Reload => "Reload",
        UnitOp::Enable { .. } => "Enable",
        UnitOp::Disable { .. } => "Disable",
        UnitOp::Mask { .. } => "Mask",
        UnitOp::Unmask { .. } => "Unmask",
        UnitOp::Reenable => "Reenable",
        UnitOp::Preset => "Preset",
        UnitOp::ResetFailed => "Reset failed",
        UnitOp::Kill { .. } => "Kill",
        UnitOp::DaemonReload(_) => "Daemon reload",
        UnitOp::Revert => "Revert",
    };
    format!("{verb} {} unit(s)?", targets.len())
}

pub(crate) fn confirm_and_run(
    op: UnitOp,
    targets: Vec<UnitId>,
    _state: &mut CystState<'_>,
) -> OverlayEffect {
    if targets.is_empty() {
        TOAST::notice(ToastStyle::Warning, "No unit selected");
        return OverlayEffect::Disable;
    }
    let cfg = &GLOBAL::cfg().auth;
    if needs_confirmation(cfg, &op, &targets) {
        let names: Vec<String> = targets.iter().map(|unit| unit.name.clone()).collect();
        let targets_for_handler = targets.clone();
        let prompt = ConfirmPrompt::new("Confirm", op_title(&op, &targets), names)
            .on_confirm(move || mutations::start_units_op(op.clone(), targets_for_handler.clone()));
        STORE::set(prompt);
        GLOBAL::send_action(Action::Overlay(OverlayId::Confirm.index()));
        OverlayEffect::Disable
    } else {
        mutations::start_units_op(op, targets);
        OverlayEffect::Disable
    }
}

fn unit_scope_for(state: &CystState<'_>) -> UnitScope {
    state
        .current_raw()
        .map(|item| item.id.scope)
        .or_else(|| VIEW::scope().scopes().into_iter().next())
        .unwrap_or(UnitScope::System)
}

fn run_command(
    command: MenuCommand,
    targets: Vec<UnitId>,
    state: &mut CystState<'_>,
) -> OverlayEffect {
    match command {
        MenuCommand::Op(op) => confirm_and_run(op, targets, state),
        MenuCommand::StartRelated(related) => {
            let scope = targets
                .first()
                .map(|unit| unit.scope)
                .unwrap_or(UnitScope::System);
            let target = UnitId::new(related, scope);
            mutations::start_units_op(UnitOp::Start, vec![target]);
            OverlayEffect::Disable
        }
        MenuCommand::KillMenu => {
            STORE::set(MenuActionContext {
                targets: targets.clone(),
            });
            GLOBAL::send_action(Action::Overlay(OverlayId::SignalMenu.index()));
            OverlayEffect::Disable
        }
        MenuCommand::JumpRelated => {
            GLOBAL::send_action(CystAction::JumpRelated);
            OverlayEffect::Disable
        }
        MenuCommand::EditOverride | MenuCommand::EditFull => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            let action = if matches!(command, MenuCommand::EditOverride) {
                ExecuteAction::EditOverride
            } else {
                ExecuteAction::EditFull
            };
            STORE::set(ExecutePayload::new(action, unit));
            state.set_interrupt(Interrupt::Execute, String::new());
            OverlayEffect::Disable
        }
        MenuCommand::ViewSourcePath => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            STORE::set(ExecutePayload::new(ExecuteAction::ViewSourcePath, unit));
            state.set_interrupt(Interrupt::Execute, String::new());
            OverlayEffect::Disable
        }
        MenuCommand::PageLogs => {
            let unit = targets
                .into_iter()
                .next()
                .unwrap_or_else(|| UnitId::new("", unit_scope_for(state)));
            STORE::set(ExecutePayload::logs(unit, JournalSourceMode::Unit));
            state.set_interrupt(Interrupt::Execute, String::new());
            OverlayEffect::Disable
        }
        MenuCommand::PageUnit => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            STORE::set(ExecutePayload::new(ExecuteAction::PageUnit, unit));
            state.set_interrupt(Interrupt::Execute, String::new());
            OverlayEffect::Disable
        }
        MenuCommand::VerifyUnit => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            mutations::verify_unit_async(unit);
            OverlayEffect::Disable
        }
        MenuCommand::CopyUnitName => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            clipboard::copy_text(unit.name, true);
            OverlayEffect::Disable
        }
        MenuCommand::CopyFilePath => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            let record = UNITS::get(&unit);
            let path = record
                .as_ref()
                .and_then(|record| {
                    record.runtime.as_ref().and_then(|runtime| {
                        let path = if !runtime.fragment_path.is_empty() {
                            runtime.fragment_path.as_str()
                        } else {
                            runtime.source_path.as_str()
                        };
                        (!path.is_empty()).then(|| path.to_string())
                    })
                })
                .or_else(|| record.as_ref().and_then(|record| record.file_path.clone()))
                .unwrap_or_else(|| unit.name.clone());
            clipboard::copy_text(path, true);
            OverlayEffect::Disable
        }
        MenuCommand::InstantiateTemplate => {
            let Some(unit) = targets.into_iter().next() else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return OverlayEffect::Disable;
            };
            STORE::set(template_prompt(&unit));
            GLOBAL::send_action(Action::Overlay(OverlayId::Prompt.index()));
            OverlayEffect::Disable
        }
        MenuCommand::DaemonReload => {
            mutations::start_daemon_reload();
            OverlayEffect::Disable
        }
        MenuCommand::ResetAllFailed => {
            let failed: Vec<UnitId> = UNITS::with(|store| {
                store
                    .units
                    .values()
                    .filter(|record| record.active_state == "failed")
                    .map(|record| record.id.clone())
                    .collect()
            });
            if failed.is_empty() {
                TOAST::notice(ToastStyle::Warning, "No failed units");
            } else {
                mutations::start_units_op(UnitOp::ResetFailed, failed);
            }
            OverlayEffect::Disable
        }
        MenuCommand::FilterMenu => {
            GLOBAL::send_action(Action::Overlay(OverlayId::Filter.index()));
            OverlayEffect::Disable
        }
        MenuCommand::OpenKernelLogs | MenuCommand::OpenAllJournal => {
            let source = if matches!(command, MenuCommand::OpenKernelLogs) {
                JournalSourceMode::Kernel
            } else {
                JournalSourceMode::All
            };
            let unit = targets
                .into_iter()
                .next()
                .unwrap_or_else(|| UnitId::new("", unit_scope_for(state)));
            STORE::set(ExecutePayload::logs(unit, source));
            state.set_interrupt(Interrupt::Execute, String::new());
            OverlayEffect::Disable
        }
        MenuCommand::ToggleScope => {
            GLOBAL::send_action(CystAction::CycleScope);
            OverlayEffect::Disable
        }
        MenuCommand::CycleSort => {
            GLOBAL::send_action(CystAction::CycleSort);
            OverlayEffect::Disable
        }
    }
}

pub struct ActionMenuOverlay {
    pub frame: FrameSetting,
    query: QueryUI,
    results: ResultsUI,
    worker: Option<Worker<MenuEntry, ()>>,
    selector: Selector,
    entries: Vec<MenuEntry>,
    targets: Vec<UnitId>,
    mouse: PickerMouse,
    area: Rect,
    query_dirty: bool,
}

impl ActionMenuOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Actions".to_string();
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
            frame,
            query,
            results: ResultsUI::new(results_config),
            worker: None,
            selector: Selector::new(),
            entries: Vec::new(),
            targets: Vec::new(),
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

    fn make_worker() -> Worker<MenuEntry, ()> {
        let mut worker = Worker::new_indexable(COLUMNS, None);
        worker.set_column_options(1, ColumnOptions::Optional | ColumnOptions::OrUseDefault);
        worker.set_stability(u32::MAX);
        worker
    }

    fn rebuild_worker(&mut self) {
        let first_init = self.worker.is_none();
        let mut worker = Self::make_worker();
        let _ = worker.injector().extend(self.entries.iter().cloned());
        if first_init {
            self.results.init(&mut worker);
        }
        self.results.invalidate_widths();
        self.results.cursor_jump(0);
        self.worker = Some(worker);
        self.query_dirty = true;
        self.results.set_dirty();
    }

    fn execute_current(&mut self, state: &mut CystState<'_>) -> OverlayEffect {
        let Some((_, entry)) = self
            .worker
            .as_ref()
            .and_then(|worker| worker.get_nth_indexed(self.results.index()))
        else {
            return OverlayEffect::None;
        };
        let command = entry.command.clone();
        let targets = self.targets.clone();
        run_command(command, targets, state)
    }

    fn execute_hotkey(&mut self, c: char, state: &mut CystState<'_>) -> Option<OverlayEffect> {
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.hotkey.to_ascii_uppercase() == c)
            .cloned()?;
        Some(run_command(entry.command, self.targets.clone(), state))
    }
}

impl Overlay<CystAction, UnitItem, ()> for ActionMenuOverlay {
    fn on_enable(&mut self, _area: &Rect, state: &mut CystState<'_>) {
        self.query.clear();
        self.mouse.reset();
        self.targets = state.map_selected_to_vec(|_, item| item.id.clone());
        STORE::set(MenuActionContext {
            targets: self.targets.clone(),
        });
        self.entries = build_entries(state);
        self.worker = None;
        self.rebuild_worker();
    }

    fn on_disable(&mut self) {
        self.query.clear();
        self.worker = None;
        self.entries.clear();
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
            PickerMouseEvent::Accept => self.execute_current(state),
        }
    }

    fn handle_input(&mut self, c: char, state: &mut CystState<'_>) -> OverlayEffect {
        if self.query.input().is_empty()
            && let Some(effect) = self.execute_hotkey(c, state)
        {
            return effect;
        }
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
            Action::Accept => return self.execute_current(state),
            Action::Quit(_) | Action::Custom(CystAction::ActionMenu) => {
                return OverlayEffect::Disable;
            }
            Action::ClearQuery => self.query.clear(),
            Action::Custom(CystAction::FilterMenu) => {
                GLOBAL::send_action(Action::Overlay(OverlayId::Filter.index()));
                return OverlayEffect::Disable;
            }
            Action::Custom(CystAction::PreviewMenu) => {
                GLOBAL::send_action(Action::Overlay(OverlayId::PreviewMenu.index()));
                return OverlayEffect::Disable;
            }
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
        let rows = self.entries.len().max(1) as u16;
        let height = (rows + self.query.height() + self.frame.height())
            .min(ui_area.height.saturating_sub(2));
        let width = 52u16.min(ui_area.width.saturating_sub(2));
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

        if self.entries.is_empty() {
            frame.render_widget(
                Paragraph::new("No actions available")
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
}
