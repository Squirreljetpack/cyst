//! Categorized checkbox filter overlay with quick presets.
//!
//! Every toggle updates `VIEW.filter`/scope and immediately requeries the main
//! unit worker, so the list behind the overlay stays live.

use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings},
    render::MMState,
    ui::{Overlay, OverlayEffect, Rect, SizeHint, utils},
};
use ratatui::{
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::{
    backend::model::{ScopeFilter, UnitKind},
    tui::{
        action::CystAction,
        columns::{self, UnitItem},
        overlays::overlay_fallback,
        state::{ActivationFilter, EnablementFilter, FilterPreset, LoadFilter, OriginFilter, VIEW},
        status,
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

const KINDS: [UnitKind; 11] = [
    UnitKind::Service,
    UnitKind::Timer,
    UnitKind::Socket,
    UnitKind::Path,
    UnitKind::Mount,
    UnitKind::Automount,
    UnitKind::Target,
    UnitKind::Slice,
    UnitKind::Scope,
    UnitKind::Swap,
    UnitKind::Device,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterRow {
    Header(&'static str),
    Preset(FilterPreset),
    Scope(ScopeFilter),
    Kind(UnitKind),
    Activation(ActivationFilter),
    Enablement(EnablementFilter),
    Load(LoadFilter),
    Templates,
    Origin(OriginFilter),
}

impl FilterRow {
    fn is_selectable(self) -> bool {
        !matches!(self, Self::Header(_))
    }
}

fn build_rows() -> Vec<FilterRow> {
    let mut rows = Vec::new();
    rows.push(FilterRow::Header("Quick presets"));
    rows.extend(FilterPreset::ALL.into_iter().map(FilterRow::Preset));
    rows.push(FilterRow::Header("Scope"));
    rows.extend(
        [ScopeFilter::All, ScopeFilter::System, ScopeFilter::User]
            .into_iter()
            .map(FilterRow::Scope),
    );
    rows.push(FilterRow::Header("Unit types"));
    rows.extend(KINDS.into_iter().map(FilterRow::Kind));
    rows.push(FilterRow::Header("Activation"));
    rows.extend(
        [
            ActivationFilter::Active,
            ActivationFilter::Inactive,
            ActivationFilter::Failed,
            ActivationFilter::Pending,
        ]
        .into_iter()
        .map(FilterRow::Activation),
    );
    rows.push(FilterRow::Header("Enablement"));
    rows.extend(
        [
            EnablementFilter::Enabled,
            EnablementFilter::Disabled,
            EnablementFilter::Static,
            EnablementFilter::Masked,
        ]
        .into_iter()
        .map(FilterRow::Enablement),
    );
    rows.push(FilterRow::Header("Load"));
    rows.extend(
        [LoadFilter::Loaded, LoadFilter::NotFound]
            .into_iter()
            .map(FilterRow::Load),
    );
    rows.push(FilterRow::Header("Form"));
    rows.push(FilterRow::Templates);
    rows.push(FilterRow::Header("Origin"));
    rows.extend(OriginFilter::ALL.into_iter().map(FilterRow::Origin));
    rows
}

fn scope_label(scope: ScopeFilter) -> &'static str {
    match scope {
        ScopeFilter::All => "all",
        ScopeFilter::System => "system",
        ScopeFilter::User => "user",
    }
}

pub struct FilterOverlay {
    pub frame: FrameSetting,
    rows: Vec<FilterRow>,
    cursor: usize,
    scroll: usize,
    area: Rect,
}

impl FilterOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Filter".to_string();
        let rows = build_rows();
        Self {
            frame,
            rows,
            cursor: 1, // first preset after header
            scroll: 0,
            area: Rect::default(),
        }
    }

    fn move_cursor(&mut self, down: bool) {
        if self.rows.is_empty() {
            return;
        }
        let mut idx = self.cursor;
        loop {
            if down {
                if idx + 1 >= self.rows.len() {
                    return;
                }
                idx += 1;
            } else {
                if idx == 0 {
                    return;
                }
                idx -= 1;
            }
            if self.rows[idx].is_selectable() {
                self.cursor = idx;
                return;
            }
        }
    }

    fn row_text(&self, index: usize) -> Line<'static> {
        let overlay_styles = &crate::tui::styles().overlay;
        let row = self.rows[index];
        match row {
            FilterRow::Header(title) => {
                Line::from(Span::styled(title.to_string(), overlay_styles.header))
            }
            FilterRow::Preset(preset) => Line::from(Span::styled(
                format!("  [{}] {}", preset.hotkey(), preset.label()),
                overlay_styles.preset,
            )),
            FilterRow::Scope(scope) => {
                let checked = VIEW::scope() == scope;
                Line::from(format!(
                    "  ({}) {}",
                    if checked { "•" } else { " " },
                    scope_label(scope)
                ))
            }
            FilterRow::Kind(kind) => {
                let checked = VIEW::with_filter(|filter| filter.visible_types.contains(&kind));
                Line::from(format!(
                    "  [{}] {} ({})",
                    if checked { "x" } else { " " },
                    kind.ext(),
                    kind.short_tag()
                ))
            }
            FilterRow::Activation(filter) => {
                let checked = VIEW::with_filter(|state| {
                    state.failed_only && filter == ActivationFilter::Failed
                        || state.activation.contains(&filter)
                });
                Line::from(format!(
                    "  [{}] {}",
                    if checked { "x" } else { " " },
                    filter
                ))
            }
            FilterRow::Enablement(filter) => {
                let checked = VIEW::with_filter(|state| state.enablement.contains(&filter));
                Line::from(format!(
                    "  [{}] {}",
                    if checked { "x" } else { " " },
                    filter
                ))
            }
            FilterRow::Load(filter) => {
                let checked = VIEW::with_filter(|state| state.load.contains(&filter));
                Line::from(format!(
                    "  [{}] {}",
                    if checked { "x" } else { " " },
                    filter
                ))
            }
            FilterRow::Templates => {
                let checked = VIEW::with_filter(|state| state.show_templates);
                Line::from(format!("  [{}] templates", if checked { "x" } else { " " }))
            }
            FilterRow::Origin(filter) => {
                let checked = VIEW::with_filter(|state| state.origin.contains(&filter));
                Line::from(format!(
                    "  [{}] {}",
                    if checked { "x" } else { " " },
                    filter
                ))
            }
        }
    }

    fn toggle_row(&mut self, row: FilterRow, state: &mut CystState<'_>) {
        match row {
            FilterRow::Header(_) => return,
            FilterRow::Preset(preset) => {
                VIEW::with_filter_mut(|filter| filter.apply_preset(preset));
            }
            FilterRow::Scope(scope) => {
                VIEW::set_scope(scope);
            }
            FilterRow::Kind(kind) => {
                VIEW::with_filter_mut(|filter| filter.toggle_type(kind));
            }
            FilterRow::Activation(filter) => {
                VIEW::with_filter_mut(|state| state.toggle_activation(filter));
            }
            FilterRow::Enablement(filter) => {
                VIEW::with_filter_mut(|state| state.toggle_enablement(filter));
            }
            FilterRow::Load(filter) => {
                VIEW::with_filter_mut(|state| state.toggle_load(filter));
            }
            FilterRow::Templates => {
                VIEW::with_filter_mut(|state| state.show_templates = !state.show_templates);
            }
            FilterRow::Origin(filter) => {
                VIEW::with_filter_mut(|state| state.toggle_origin(filter));
            }
        }
        columns::requery(state);
        status::update_status(state);
    }

    fn apply_preset(&mut self, preset: FilterPreset, state: &mut CystState<'_>) {
        VIEW::with_filter_mut(|filter| filter.apply_preset(preset));
        columns::requery(state);
        status::update_status(state);
    }
}

impl Overlay<CystAction, UnitItem, ()> for FilterOverlay {
    fn on_enable(&mut self, _area: &Rect, _state: &mut CystState<'_>) {
        self.rows = build_rows();
        self.cursor = self
            .rows
            .iter()
            .position(|row| row.is_selectable())
            .unwrap_or(0);
        self.scroll = 0;
    }

    fn handle_input(&mut self, c: char, state: &mut CystState<'_>) -> OverlayEffect {
        if let Some(preset) = FilterPreset::ALL
            .into_iter()
            .find(|preset| preset.hotkey() == c)
        {
            self.apply_preset(preset, state);
            return OverlayEffect::None;
        }
        if c == ' ' {
            let row = self.rows[self.cursor];
            self.toggle_row(row, state);
        }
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
                    self.move_cursor(false);
                }
                OverlayEffect::None
            }
            Action::Down(n) => {
                for _ in 0..*n {
                    self.move_cursor(true);
                }
                OverlayEffect::None
            }
            Action::Accept => {
                let row = self.rows[self.cursor];
                self.toggle_row(row, state);
                OverlayEffect::None
            }
            Action::Quit(_) | Action::ClearQuery | Action::Custom(CystAction::FilterMenu) => {
                OverlayEffect::Disable
            }
            _ => overlay_fallback(action),
        }
    }

    fn area(&mut self, ui_area: &Rect, layout: &OverlayLayoutSettings) {
        let height = (self.rows.len() as u16 + 2 + self.frame.height())
            .min(ui_area.height.saturating_sub(2));
        let width = 44u16.min(ui_area.width.saturating_sub(2));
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
    }

    fn draw(&mut self, frame: &mut matchmaker::ui::Frame) {
        let area = self.area;
        frame.render_widget(Clear, area);
        let block = self.frame.as_block();
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let visible_h = inner.height.saturating_sub(1) as usize;
        if visible_h == 0 {
            return;
        }
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + visible_h {
            self.scroll = self.cursor + 1 - visible_h;
        }

        let overlay_styles = &crate::tui::styles().overlay;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for index in self.scroll..self.rows.len().min(self.scroll + visible_h) {
            let mut line = self.row_text(index);
            if index == self.cursor && self.rows[index].is_selectable() {
                line = line.patch_style(overlay_styles.selection);
            }
            lines.push(line);
        }
        let body = Rect::new(inner.x, inner.y, inner.width, visible_h as u16);
        frame.render_widget(Paragraph::new(lines), body);

        let hint = Line::from(Span::styled(
            "Enter/Space toggle · Esc close",
            overlay_styles.muted,
        ));
        let hint_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            1,
        );
        frame.render_widget(Paragraph::new(hint), hint_area);
    }
}
