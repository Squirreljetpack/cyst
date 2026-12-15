//! Reusable modal confirmation overlay consuming a [`ConfirmPrompt`] from
//! `STORE` in `on_enable`.

use std::fmt;

use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings},
    render::MMState,
    ui::{Overlay, OverlayEffect, Rect, SizeHint, utils},
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
};

use crate::tui::{action::CystAction, columns::UnitItem, overlays::overlay_fallback, state::STORE};

type CystState<'a> = MMState<'a, UnitItem, ()>;

/// A confirmation prompt staged into `STORE` before opening [`ConfirmOverlay`].
pub struct ConfirmPrompt {
    pub title: String,
    pub message: String,
    pub targets: Vec<String>,
    pub on_confirm: Option<Box<dyn FnOnce()>>,
    pub cursor: usize,
    pub scroll: u16,
}

impl fmt::Debug for ConfirmPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfirmPrompt")
            .field("title", &self.title)
            .field("message", &self.message)
            .field("targets", &self.targets)
            .field("has_handler", &self.on_confirm.is_some())
            .field("cursor", &self.cursor)
            .field("scroll", &self.scroll)
            .finish()
    }
}

impl Default for ConfirmPrompt {
    fn default() -> Self {
        Self {
            title: "Confirm".to_string(),
            message: "Are you sure?".to_string(),
            targets: Vec::new(),
            on_confirm: None,
            cursor: 1, // default to No
            scroll: 0,
        }
    }
}

impl ConfirmPrompt {
    pub fn new(title: impl Into<String>, message: impl Into<String>, targets: Vec<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            targets,
            on_confirm: None,
            cursor: 1,
            scroll: 0,
        }
    }

    pub fn on_confirm(mut self, handler: impl FnOnce() + 'static) -> Self {
        self.on_confirm = Some(Box::new(handler));
        self
    }
}

pub struct ConfirmOverlay {
    pub frame: FrameSetting,
    prompt: ConfirmPrompt,
    area: Rect,
}

impl ConfirmOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Confirm".to_string();
        Self {
            frame,
            prompt: ConfirmPrompt::default(),
            area: Rect::default(),
        }
    }

    fn accept(&mut self) -> OverlayEffect {
        let yes = self.prompt.cursor == 0;
        let handler = if yes {
            self.prompt.on_confirm.take()
        } else {
            None
        };
        if let Some(handler) = handler {
            handler();
        }
        OverlayEffect::Disable
    }
}

impl Overlay<CystAction, UnitItem, ()> for ConfirmOverlay {
    fn on_enable(&mut self, _area: &Rect, _state: &mut CystState<'_>) {
        self.prompt = STORE::take::<ConfirmPrompt>().unwrap_or_default();
        self.prompt.cursor = self.prompt.cursor.min(1);
    }

    fn on_disable(&mut self) {
        self.prompt = ConfirmPrompt::default();
    }

    fn handle_input(&mut self, c: char, _state: &mut CystState<'_>) -> OverlayEffect {
        if c.eq_ignore_ascii_case(&'y') {
            self.prompt.cursor = 0;
            return self.accept();
        }
        if c.eq_ignore_ascii_case(&'n') {
            self.prompt.cursor = 1;
            return OverlayEffect::Disable;
        }
        OverlayEffect::None
    }

    fn handle_action(
        &mut self,
        action: &Action<CystAction>,
        _state: &mut CystState<'_>,
    ) -> OverlayEffect {
        match action {
            Action::ForwardChar | Action::BackwardChar => {
                self.prompt.cursor = 1 - self.prompt.cursor.min(1);
                OverlayEffect::None
            }
            Action::Up(n) => {
                self.prompt.scroll = self.prompt.scroll.saturating_sub(*n);
                OverlayEffect::None
            }
            Action::Down(n) => {
                let max = self.prompt.targets.len().saturating_sub(1) as u16;
                self.prompt.scroll = (self.prompt.scroll + *n).min(max);
                OverlayEffect::None
            }
            Action::HalfPageUp => {
                self.prompt.scroll = self.prompt.scroll.saturating_sub(5);
                OverlayEffect::None
            }
            Action::HalfPageDown => {
                let max = self.prompt.targets.len().saturating_sub(1) as u16;
                self.prompt.scroll = (self.prompt.scroll + 5).min(max);
                OverlayEffect::None
            }
            Action::Accept => self.accept(),
            Action::Quit(_) | Action::ClearQuery => OverlayEffect::Disable,
            _ => overlay_fallback(action),
        }
    }

    fn area(&mut self, ui_area: &Rect, layout: &OverlayLayoutSettings) {
        let max_target_len = self
            .prompt
            .targets
            .iter()
            .map(|target| target.chars().count())
            .max()
            .unwrap_or(0) as u16;
        let width = (max_target_len + 10)
            .max(self.prompt.message.chars().count() as u16 + 4)
            .clamp(28, 84)
            .min(ui_area.width.saturating_sub(2));
        let rows = self.prompt.targets.len().min(10) as u16;
        let height = (4 + rows).min(ui_area.height.saturating_sub(2));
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
        let block = self.frame.as_block().title(self.prompt.title.clone());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let rows_available = inner
            .height
            .saturating_sub(3)
            .min(self.prompt.targets.len() as u16) as usize;
        let max_scroll = self.prompt.targets.len().saturating_sub(rows_available);
        self.prompt.scroll = self.prompt.scroll.min(max_scroll as u16);

        let overlay_styles = &crate::tui::styles().overlay;
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(Span::styled(
            self.prompt.message.clone(),
            overlay_styles.hotkey,
        )));
        if !self.prompt.targets.is_empty() {
            lines.push(Line::default());
        }
        for target in self
            .prompt
            .targets
            .iter()
            .skip(self.prompt.scroll as usize)
            .take(rows_available)
        {
            lines.push(Line::from(Span::styled(
                format!("  • {target}"),
                overlay_styles.accent,
            )));
        }

        let body_h = inner.height.saturating_sub(2);
        let body_area = Rect::new(inner.x, inner.y, inner.width, body_h);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);

        let options_y = inner.y + inner.height.saturating_sub(1);
        let yes_base: Style = overlay_styles.danger.into();
        let yes_style = if self.prompt.cursor == 0 {
            yes_base.add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            yes_base
        };
        let no_base: Style = overlay_styles.item.into();
        let no_style = if self.prompt.cursor == 1 {
            no_base.add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            no_base
        };
        let options = Line::from(vec![
            Span::styled(" Yes [y] ", yes_style),
            Span::raw("   "),
            Span::styled(" No [n] ", no_style),
        ]);
        let options_area = Rect::new(inner.x, options_y, inner.width, 1);
        frame.render_widget(Paragraph::new(options), options_area);
    }
}
