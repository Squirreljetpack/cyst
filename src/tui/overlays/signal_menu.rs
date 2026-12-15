//! Hotkeyed signal selector opened from the action menu's `Kill…` entry.

use matchmaker::{
    action::Action,
    config::{FrameSetting, OverlayLayoutSettings},
    render::MMState,
    ui::{Overlay, OverlayEffect, Rect, SizeHint, utils},
};
use ratatui::{
    style::Style,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

use crate::{
    backend::{auth::UnitOp, model::UnitId},
    tui::{
        action::CystAction,
        columns::UnitItem,
        mutations,
        overlays::{OverlayId, confirm::ConfirmPrompt, overlay_fallback},
        state::{GLOBAL, MenuActionContext, STORE, TOAST, ToastStyle},
    },
};

type CystState<'a> = MMState<'a, UnitItem, ()>;

#[derive(Debug, Clone, Copy)]
struct SignalItem {
    label: &'static str,
    signal: &'static str,
    hotkey: char,
}

const SIGNALS: [SignalItem; 7] = [
    SignalItem {
        label: "SIGTERM [t]",
        signal: "SIGTERM",
        hotkey: 't',
    },
    SignalItem {
        label: "SIGHUP [h]",
        signal: "SIGHUP",
        hotkey: 'h',
    },
    SignalItem {
        label: "SIGINT [i]",
        signal: "SIGINT",
        hotkey: 'i',
    },
    SignalItem {
        label: "SIGQUIT [q]",
        signal: "SIGQUIT",
        hotkey: 'q',
    },
    SignalItem {
        label: "SIGKILL [9]",
        signal: "SIGKILL",
        hotkey: '9',
    },
    SignalItem {
        label: "SIGUSR1 [1]",
        signal: "SIGUSR1",
        hotkey: '1',
    },
    SignalItem {
        label: "SIGUSR2 [2]",
        signal: "SIGUSR2",
        hotkey: '2',
    },
];

pub struct SignalMenuOverlay {
    pub frame: FrameSetting,
    targets: Vec<UnitId>,
    cursor: usize,
    area: Rect,
}

impl SignalMenuOverlay {
    pub fn new(mut frame: FrameSetting) -> Self {
        frame.title = "Signal".to_string();
        Self {
            frame,
            targets: Vec::new(),
            cursor: 0,
            area: Rect::default(),
        }
    }

    fn select(&mut self, signal: &str) -> OverlayEffect {
        if self.targets.is_empty() {
            TOAST::notice(ToastStyle::Warning, "No unit selected");
            return OverlayEffect::Disable;
        }
        let targets = self.targets.clone();
        if signal == "SIGKILL" && GLOBAL::cfg().auth.confirm_destructive {
            let names: Vec<String> = targets.iter().map(|unit| unit.name.clone()).collect();
            let targets_for_confirm = targets.clone();
            let prompt = ConfirmPrompt::new(
                "Send SIGKILL",
                format!("Send SIGKILL to {} unit(s)?", targets.len()),
                names,
            )
            .on_confirm(move || {
                mutations::start_units_op(
                    UnitOp::Kill {
                        signal: "SIGKILL".to_string(),
                    },
                    targets_for_confirm,
                );
            });
            STORE::set(prompt);
            GLOBAL::send_action(Action::Overlay(OverlayId::Confirm.index()));
        } else {
            mutations::start_units_op(
                UnitOp::Kill {
                    signal: signal.to_string(),
                },
                targets,
            );
        }
        OverlayEffect::Disable
    }
}

impl Overlay<CystAction, UnitItem, ()> for SignalMenuOverlay {
    fn on_enable(&mut self, _area: &Rect, state: &mut CystState<'_>) {
        self.cursor = 0;
        self.targets = STORE::get::<MenuActionContext>()
            .map(|ctx| ctx.targets)
            .filter(|targets| !targets.is_empty())
            .unwrap_or_else(|| state.map_selected_to_vec(|_, item| item.id.clone()));
    }

    fn handle_input(&mut self, c: char, _state: &mut CystState<'_>) -> OverlayEffect {
        if let Some(item) = SIGNALS
            .iter()
            .find(|item| item.hotkey.eq_ignore_ascii_case(&c))
        {
            return self.select(item.signal);
        }
        OverlayEffect::None
    }

    fn handle_action(
        &mut self,
        action: &Action<CystAction>,
        _state: &mut CystState<'_>,
    ) -> OverlayEffect {
        match action {
            Action::Up(n) => {
                self.cursor = self.cursor.saturating_sub(*n as usize);
                OverlayEffect::None
            }
            Action::Down(n) => {
                self.cursor = (self.cursor + *n as usize).min(SIGNALS.len() - 1);
                OverlayEffect::None
            }
            Action::Accept => {
                let signal = SIGNALS[self.cursor].signal;
                self.select(signal)
            }
            Action::Quit(_) | Action::ClearQuery => OverlayEffect::Disable,
            _ => overlay_fallback(action),
        }
    }

    fn area(&mut self, ui_area: &Rect, layout: &OverlayLayoutSettings) {
        let height =
            (SIGNALS.len() as u16 + 2 + self.frame.height()).min(ui_area.height.saturating_sub(2));
        let width = 32u16.min(ui_area.width.saturating_sub(2));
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
        let lines: Vec<Line<'static>> = SIGNALS
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let selected = idx == self.cursor;
                let style: Style = if selected {
                    overlay_styles.selected.into()
                } else {
                    overlay_styles.item.into()
                };
                let prefix = if selected { "› " } else { "  " };
                Line::from(Span::styled(format!("{prefix}{}", item.label), style))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
