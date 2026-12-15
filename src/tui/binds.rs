//! Default keybindings and user `mm.toml` bind layering.

use matchmaker::{
    Action, Actions, bindmap,
    binds::{BindMap, BindMapExt, PrefixFilter, Trigger, TriggerKind, key},
};

use crate::tui::{
    action::CystAction,
    state::view::{CycleOption, PreviewMode},
};

fn semantic_trigger(
    name: impl Into<String>,
    action: Action<CystAction>,
) -> (Trigger, Actions<CystAction>) {
    (
        Trigger {
            kind: TriggerKind::Semantic(name.into()),
            mode: PrefixFilter::default(),
        },
        Actions::from(action),
    )
}

/// Code-level default bindings, layered underneath the user's `mm.toml` binds.
pub fn default_binds() -> BindMap<CystAction> {
    let mut binds = BindMap::default_binds().with_extras();

    let cyst = bindmap!(
        key!(enter) => CystAction::ActionMenu,
        key!(alt-enter) => Action::Accept,
        key!(shift-enter) => CystAction::AcceptBackward,
        key!(ctrl-e), key!(F2) => CystAction::FilterMenu,
        key!(ctrl-p) => CystAction::ShowPreview,
        key!(alt-shift-p), key!(F3) => CystAction::PreviewMenu,
        key!(ctrl-o) => CystAction::EditUnit,
        key!(alt-d), key!(ctrl-r) => CystAction::DaemonReload,
        key!(alt-g) => CystAction::JumpRelated,
        key!(tab) => [Action::ToggleSelection, Action::Down(1)],
        key!(shift-tab), key!(BackTab) => [Action::ToggleSelection, Action::Up(1)],
        key!(ctrl-a) => Action::CycleSelections,
        key!(ctrl-shift-a) => Action::ClearSelections,
        key!(alt-u) => CystAction::CycleScope,
        key!(alt-s) => CystAction::CycleSort,
        key!(alt-f) => CystAction::FilterFailed,
        key!(alt-i) => CystAction::CycleOption(CycleOption::Footer),
        key!(alt-p) => CystAction::NextPreviewMode,
        key!(alt-1) => CystAction::SetPreviewMode(PreviewMode::Unit),
        key!(alt-2) => CystAction::SetPreviewMode(PreviewMode::Status),
        key!(alt-3) => CystAction::SetPreviewMode(PreviewMode::Deps),
        key!(alt-4) => CystAction::SetPreviewMode(PreviewMode::Props),
        key!(F4) => CystAction::CycleOption(CycleOption::LogOrder),
        key!(F6) => CystAction::CycleOption(CycleOption::LogBoot),
        key!(F7) => CystAction::CycleOption(CycleOption::LogPriority),
        key!(F8) => CystAction::CycleOption(CycleOption::LogLines),
        key!(F9) => CystAction::CycleOption(CycleOption::LogAfter),
        key!(F10) => CystAction::CycleOption(CycleOption::LogBefore),
        key!(alt-o) => CystAction::ShowUnitLogs,
        key!(alt-v) => CystAction::PageUnit,
        key!(alt-y) => CystAction::CopyUnitPath,
        key!(F1) => CystAction::PageHelp,
        key!(F5) => CystAction::Refresh,
    );
    binds.extend(cyst);

    // Clickable status chips dispatch `Action::Semantic`, resolved through the
    // bind map, so register one semantic trigger per chip action.
    let (trigger, actions) = semantic_trigger(
        CystAction::CycleScopeChip.to_string(),
        Action::Custom(CystAction::CycleScopeChip),
    );
    binds.insert(trigger, actions);
    let (trigger, actions) = semantic_trigger(
        CystAction::FilterFailed.to_string(),
        Action::Custom(CystAction::FilterFailed),
    );
    binds.insert(trigger, actions);
    let (trigger, actions) = semantic_trigger(
        Action::<CystAction>::ClearSelections.to_string(),
        Action::ClearSelections,
    );
    binds.insert(trigger, actions);
    let (trigger, actions) = semantic_trigger(
        "preview:cycle".to_string(),
        Action::Custom(CystAction::NextPreviewMode),
    );
    binds.insert(trigger, actions);
    let (trigger, actions) = semantic_trigger(
        CystAction::EnableToastRefresh.to_string(),
        Action::Custom(CystAction::EnableToastRefresh),
    );
    binds.insert(trigger, actions);

    binds
}

/// Layer user-configured binds over [`default_binds`].
///
/// An empty action list in the user's config removes that default binding.
/// Semantic cycles are reported and left to fail resolution rather than
/// silently looping.
pub fn merge_binds(mut user: BindMap<CystAction>) -> BindMap<CystAction> {
    let mut binds = default_binds();
    binds.extend(std::mem::take(&mut user));
    binds.retain(|_, actions| !actions.is_empty());
    if let Err(err) = binds.check_cycles() {
        log::error!("Invalid keybinding cycle: {err}");
    }
    binds
}

#[cfg(test)]
mod tests {
    use super::*;
    use matchmaker::binds::key;

    #[test]
    fn defaults_include_phase2_navigation_and_status_triggers() {
        let binds = default_binds();
        let resolved = binds.resolve_semantics(&[]);
        assert!(matches!(
            resolved
                .get(&TriggerKind::Key(key!(alt - enter)))
                .map(|a| &a.0[0]),
            Some(Action::Accept)
        ));
        assert!(
            resolved
                .get(&TriggerKind::Key(key!(alt - s)))
                .is_some_and(|a| a.0 == vec![Action::Custom(CystAction::CycleSort)])
        );
        assert!(
            resolved
                .get(&TriggerKind::Semantic("CycleScopeChip".into()))
                .is_some_and(|a| a.0 == vec![Action::Custom(CystAction::CycleScopeChip)])
        );
        assert!(
            resolved
                .get(&TriggerKind::Semantic("preview:cycle".into()))
                .is_some_and(|a| a.0 == vec![Action::Custom(CystAction::NextPreviewMode)])
        );
        assert!(matches!(
            resolved.get(&TriggerKind::Key(key!(F1))).map(|a| &a.0[0]),
            Some(Action::Custom(CystAction::PageHelp))
        ));
        assert!(matches!(
            resolved
                .get(&TriggerKind::Key(key!(alt - h)))
                .map(|a| &a.0[0]),
            Some(Action::Help(_))
        ));
        assert!(matches!(
            resolved.get(&TriggerKind::Key(key!('?'))).map(|a| &a.0[0]),
            Some(Action::SwitchPreview(None))
        ));
    }
}
