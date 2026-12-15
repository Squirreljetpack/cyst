//! Reusable text prompt overlay consuming a [`PromptRequest`] from `STORE`
//! in `on_enable`. Used for template `@instance` instantiation.

use std::fmt;

use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings, QueryConfig},
    render::MMState,
    ui::{Overlay, OverlayEffect, QueryUI, Rect, SizeHint, utils},
};
use ratatui::{
    layout::Position,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::{
    backend::model::{UnitId, UnitKind},
    tui::{
        action::CystAction,
        columns::UnitItem,
        overlays::overlay_fallback,
        state::{STORE, units::UNITS},
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

/// A prompt request staged into `STORE` before opening [`PromptOverlay`].
pub struct PromptRequest {
    pub title: String,
    pub template: UnitId,
    pub initial: String,
    pub on_submit: Option<Box<dyn FnOnce(String)>>,
}

impl fmt::Debug for PromptRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PromptRequest")
            .field("title", &self.title)
            .field("template", &self.template)
            .field("initial", &self.initial)
            .field("has_handler", &self.on_submit.is_some())
            .finish()
    }
}

impl PromptRequest {
    pub fn new(title: impl Into<String>, template: UnitId, initial: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            template,
            initial: initial.into(),
            on_submit: None,
        }
    }

    pub fn on_submit(mut self, handler: impl FnOnce(String) + 'static) -> Self {
        self.on_submit = Some(Box::new(handler));
        self
    }
}

/// Normalize the prompt text into an instance unit name for `template`.
pub fn template_ext(template: &UnitId) -> &'static str {
    let ext = UnitKind::from_unit_name(&template.name).ext();
    if ext.is_empty() { "service" } else { ext }
}

fn template_base(template: &UnitId) -> String {
    template.unit_stem().trim_end_matches('@').to_string()
}

fn normalize_instance_name(template: &UnitId, input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let ext = template_ext(template);
    if let Some((prefix, param)) = input.split_once('@') {
        if prefix.is_empty() || param.trim().is_empty() {
            return None;
        }
        let name = if input.contains('.') {
            input.to_string()
        } else {
            format!("{input}.{ext}")
        };
        return Some(name);
    }
    let base = template_base(template);
    let instance = input.strip_suffix(&format!(".{ext}")).unwrap_or(input);
    if instance.is_empty() {
        return None;
    }
    Some(format!("{base}@{instance}.{ext}"))
}

/// Build a prompt request for instantiating the given template unit.
pub fn template_prompt(template: &UnitId) -> PromptRequest {
    let ext = template_ext(template);
    let base = template_base(template);
    let initial = format!("{base}@");
    let title = format!("Instantiate {}", template.name);
    let template_for_handler = template.clone();
    PromptRequest::new(title, template.clone(), initial).on_submit(move |input| {
        if let Some(name) = normalize_instance_name(&template_for_handler, &input) {
            let instance = UnitId::new(name, template_for_handler.scope);
            crate::tui::mutations::start_units_op(
                crate::backend::auth::UnitOp::Start,
                vec![instance],
            );
        } else {
            crate::tui::state::TOAST::notice(
                crate::tui::state::ToastStyle::Warning,
                format!("Invalid instance name for template .{ext}"),
            );
        }
    })
}

fn active_instance_hints(template: &UnitId) -> Vec<String> {
    let prefix = format!("{}@", template_base(template));
    let mut hints: Vec<String> = UNITS::with(|store| {
        store
            .units
            .values()
            .filter(|record| {
                record.id.scope == template.scope
                    && !record.is_template
                    && record.id.name.starts_with(&prefix)
                    && record.id.name != template.name
                    && record.active_state == "active"
            })
            .map(|record| record.id.name.clone())
            .collect()
    });
    hints.sort();
    hints.dedup();
    hints
}

pub struct PromptOverlay {
    pub frame: FrameSetting,
    request: Option<PromptRequest>,
    input: QueryUI,
    area: Rect,
}

impl PromptOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Prompt".to_string();
        let mut input = QueryUI::new(QueryConfig {
            prompt: String::new(),
            ..Default::default()
        });
        input.show_border = false;
        Self {
            frame,
            request: None,
            input,
            area: Rect::default(),
        }
    }

    fn submit(&mut self) -> OverlayEffect {
        let Some(request) = self.request.as_mut() else {
            return OverlayEffect::Disable;
        };
        let value = self.input.input();
        let handler = request.on_submit.take();
        if let Some(handler) = handler {
            handler(value);
        }
        OverlayEffect::Disable
    }

    fn preview_name(&self) -> Option<String> {
        let request = self.request.as_ref()?;
        normalize_instance_name(&request.template, &self.input.input())
    }
}

impl Overlay<CystAction, UnitItem, ()> for PromptOverlay {
    fn on_enable(&mut self, _area: &Rect, _state: &mut CystState<'_>) {
        self.request = STORE::take::<PromptRequest>();
        self.input.clear();
        if let Some(request) = &self.request {
            self.frame.title = request.title.clone();
            if request.initial.is_empty() {
                self.input.set(Option::<String>::None, 0);
            } else {
                self.input.set(Some(request.initial.clone()), u16::MAX);
            }
        } else {
            self.frame.title = "Prompt".to_string();
        }
    }

    fn on_disable(&mut self) {
        self.request = None;
        self.input.clear();
    }

    fn handle_input(&mut self, c: char, _state: &mut CystState<'_>) -> OverlayEffect {
        if self.request.is_some() {
            self.input.push_char(c);
        }
        OverlayEffect::None
    }

    fn handle_action(
        &mut self,
        action: &Action<CystAction>,
        _state: &mut CystState<'_>,
    ) -> OverlayEffect {
        if self.request.is_none() {
            return match action {
                Action::Quit(_) | Action::Accept => OverlayEffect::Disable,
                _ => overlay_fallback(action),
            };
        }
        match action {
            Action::Accept => return self.submit(),
            Action::Quit(_) => return OverlayEffect::Disable,
            Action::ClearQuery => self.input.clear(),
            Action::ForwardChar => self.input.forward_char(),
            Action::BackwardChar => self.input.backward_char(),
            Action::ForwardWord => self.input.forward_word(),
            Action::BackwardWord => self.input.backward_word(),
            Action::DeleteChar => self.input.delete(),
            Action::DeleteWord => self.input.delete_word(),
            Action::DeleteLineStart => self.input.delete_line_start(),
            Action::DeleteLineEnd => self.input.delete_line_end(),
            Action::SetQuery(context) => self.input.set(Some(context.clone()), u16::MAX),
            Action::InsertQuery(context) => self.input.insert_str(context),
            _ => return overlay_fallback(action),
        }
        OverlayEffect::None
    }

    fn area(&mut self, ui_area: &Rect, layout: &OverlayLayoutSettings) {
        let width = 60.min(ui_area.width.saturating_sub(2)).max(24);
        let height = 8.min(ui_area.height.saturating_sub(2)).max(4);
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

        let overlay_styles = &crate::tui::styles().overlay;
        let Some(request) = &self.request else {
            frame.render_widget(
                Paragraph::new("No pending prompt").style(overlay_styles.muted),
                inner,
            );
            return;
        };

        self.input.update_width(inner.width);
        self.input.scroll_to_cursor();

        let prompt_accent: Style = overlay_styles.accent.into();
        let mut lines: Vec<Line<'static>> = Vec::new();
        let input_line = Line::from(vec![
            Span::styled("> ", prompt_accent.add_modifier(Modifier::BOLD)),
            Span::raw(self.input.render().to_string()),
        ]);
        lines.push(input_line);

        if let Some(preview) = self.preview_name() {
            lines.push(Line::from(Span::styled(
                format!("  Instance: {preview}"),
                overlay_styles.success,
            )));
        }

        let hints = active_instance_hints(&request.template);
        if hints.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No active instances",
                overlay_styles.muted,
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "  Active instances:",
                overlay_styles.header,
            )));
            for hint in hints.into_iter().take(5) {
                lines.push(Line::from(Span::styled(
                    format!("    {hint}"),
                    overlay_styles.item,
                )));
            }
        }
        lines.push(Line::from(Span::styled(
            "  Enter submit · Esc cancel",
            overlay_styles.muted,
        )));

        frame.render_widget(Paragraph::new(lines), inner);
        frame.set_cursor_position(Position::new(
            inner.x + 2 + self.input.cursor_rel_offset(),
            inner.y,
        ));
    }
}
