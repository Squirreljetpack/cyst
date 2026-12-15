//! TUI overlay implementations registered in [`OverlayId`] order.

pub mod action_menu;
pub mod confirm;
pub mod filter;
pub mod picker_mouse;
pub mod preview_menu;
pub mod prompt;
pub mod signal_menu;

use matchmaker::ui::OverlayEffect;

use crate::tui::action::CystAction;

/// Registration order for `PickOptions::overlay(...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum OverlayId {
    ActionMenu = 0,
    SignalMenu = 1,
    Filter = 2,
    PreviewMenu = 3,
    Confirm = 4,
    Prompt = 5,
}

impl OverlayId {
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Fallback effect for actions an overlay did not consume: background
/// internal updates, preview resize/scroll navigation pass through to the
/// main picker, everything else is swallowed by the modal overlay.
pub fn overlay_fallback(action: &matchmaker::Action<CystAction>) -> OverlayEffect {
    use matchmaker::Action;
    let passthrough = matches!(
        action,
        Action::ExpandPreview(_)
            | Action::ShrinkPreview(_)
            | Action::PreviewUp(_)
            | Action::PreviewDown(_)
            | Action::PreviewHalfPageUp
            | Action::PreviewHalfPageDown
            | Action::PreviewHScroll(_)
            | Action::PreviewScroll(_)
            | Action::PreviewJump
            | Action::Custom(CystAction::ApplyUnits(_))
            | Action::Custom(CystAction::ApplyUnitFiles(_))
            | Action::Custom(CystAction::ApplyRuntimeInfo(..))
            | Action::Custom(CystAction::InvalidateUnits(_))
            | Action::Custom(CystAction::RefreshSilent)
            | Action::Custom(CystAction::AuthFallback(_))
            | Action::Custom(CystAction::RemoteEscalation(_))
    );
    if passthrough {
        OverlayEffect::Passthrough
    } else {
        OverlayEffect::None
    }
}
