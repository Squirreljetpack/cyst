use std::fmt::{self, Display};
use std::str::FromStr;

use crate::{
    backend::{
        dbus::ServiceList,
        model::{ScopeFilter, UnitId, UnitRecord, UnitRuntimeInfo},
    },
    tui::state::view::{CycleOption, PreviewMode},
};

/// Human-readable scope name used in actions, status chips, and footer badges.
pub fn scope_label(scope: ScopeFilter) -> &'static str {
    match scope {
        ScopeFilter::All => "all",
        ScopeFilter::System => "system",
        ScopeFilter::User => "user",
    }
}

fn parse_scope_filter(value: &str) -> Option<ScopeFilter> {
    match value.trim().to_ascii_lowercase().as_str() {
        "all" => Some(ScopeFilter::All),
        "system" | "sys" => Some(ScopeFilter::System),
        "user" | "usr" => Some(ScopeFilter::User),
        _ => None,
    }
}

/// Custom actions emitted by cyst's keybindings, status chips, and async tasks.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CystAction {
    /// Replace/update loaded unit records from `ListUnitsByPatterns`.
    ApplyUnits(ServiceList),
    /// Merge available unit-file records from `ListUnitFilesByPatterns`.
    ApplyUnitFiles(Vec<UnitRecord>),
    /// Attach lazily fetched runtime properties for one unit.
    ApplyRuntimeInfo(UnitId, UnitRuntimeInfo),
    /// Invalidate rendered rows for the given units after an in-place update.
    InvalidateUnits(Vec<UnitId>),
    /// Cycle the active scope filter all → system → user.
    CycleScope,
    /// Cycle the unified status-bar scope token
    /// `[all] → [sys] → [usr] → [all*] → [all]`.
    CycleScopeChip,
    /// Jump directly to a scope filter.
    SetScope(ScopeFilter),
    /// Cycle the unit sort mode kind → state → alpha → scope.
    CycleSort,
    /// Toggle the failed-only filter (used by the failed status chip).
    FilterFailed,
    /// Cycle the preview pane mode logs → status → unit → deps → props.
    NextPreviewMode,
    /// Cycle the preview pane mode backwards.
    PrevPreviewMode,
    /// Jump directly to a preview mode.
    SetPreviewMode(PreviewMode),
    /// Cycle a visual-state option (log order, lines, time bounds, boot, priority).
    CycleOption(CycleOption),
    /// Open the selected unit's logs in the fullscreen pager.
    ShowUnitLogs,
    /// Open all-units journal logs in the fullscreen pager.
    ShowAllLogs,
    /// Open kernel logs in the fullscreen pager.
    ShowKernelLogs,
    /// Expand the current preview pane content in the fullscreen pager.
    ShowPreview,
    /// Open the selected unit's file in the fullscreen pager.
    PageUnit,
    /// Edit the selected unit with `systemctl edit`.
    EditUnit,
    /// Copy the selected unit's file path (fallback: unit name).
    CopyUnitPath,
    /// Copy the selected unit's name.
    CopyUnitName,
    /// Open the quick-start help in the fullscreen pager.
    PageHelp,
    /// Re-fetch loaded units and unit files.
    Refresh,
    /// Re-fetch loaded units and unit files without a manual-refresh toast.
    RefreshSilent,
    /// Clear all displayed toasts without restoring the unit info toast.
    DismissToast,
    /// Open the unified action menu overlay.
    ActionMenu,
    /// Open the filter overlay.
    FilterMenu,
    /// Open the live preview options overlay.
    PreviewMenu,
    /// Open the reusable confirm overlay (consuming a staged prompt, if any).
    Confirm,
    /// Open the reusable prompt overlay (consuming a staged request, if any).
    Prompt,
    /// Previous-step variant of Accept inside overlay menus (`Shift-Enter`).
    AcceptBackward,
    /// Reload the systemd manager for the active scope(s).
    DaemonReload,
    /// Jump to the unit related to the current one.
    JumpRelated,
    /// Run an interactive auth fallback command batch staged by a background task.
    AuthFallback(Vec<Vec<String>>),
    /// Ask the user to confirm a remote escalation command batch.
    RemoteEscalation(Vec<Vec<String>>),
    /// Unit mutation actions usable from key bindings.
    StartUnit,
    StopUnit,
    RestartUnit,
    ReloadUnit,
    EnableUnit,
    DisableUnit,
    MaskUnit,
    UnmaskUnit,
    ResetFailedUnit,
    KillUnit,
    /// Generic no-op.
    Noop,
    /// Toggle line wrapping in the toast log.
    ToggleToastWrap,
    /// Re-enable refreshing the unit info toast on cursor changes.
    EnableToastRefresh,
}

impl Display for CystAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CystAction::ApplyUnits(_) => write!(f, "ApplyUnits"),
            CystAction::ApplyUnitFiles(_) => write!(f, "ApplyUnitFiles"),
            CystAction::ApplyRuntimeInfo(..) => write!(f, "ApplyRuntimeInfo"),
            CystAction::InvalidateUnits(_) => write!(f, "InvalidateUnits"),
            CystAction::CycleScope => write!(f, "CycleScope"),
            CystAction::CycleScopeChip => write!(f, "CycleScopeChip"),
            CystAction::SetScope(scope) => write!(f, "SetScope({})", scope_label(*scope)),
            CystAction::CycleSort => write!(f, "CycleSort"),
            CystAction::FilterFailed => write!(f, "FilterFailed"),
            CystAction::NextPreviewMode => write!(f, "NextPreviewMode"),
            CystAction::PrevPreviewMode => write!(f, "PrevPreviewMode"),
            CystAction::SetPreviewMode(mode) => write!(f, "SetPreviewMode({mode})"),
            CystAction::CycleOption(option) => write!(f, "CycleOption({option})"),
            CystAction::ShowUnitLogs => write!(f, "ShowUnitLogs"),
            CystAction::ShowAllLogs => write!(f, "ShowAllLogs"),
            CystAction::ShowKernelLogs => write!(f, "ShowKernelLogs"),
            CystAction::ShowPreview => write!(f, "ShowPreview"),
            CystAction::PageUnit => write!(f, "PageUnit"),
            CystAction::EditUnit => write!(f, "EditUnit"),
            CystAction::CopyUnitPath => write!(f, "CopyUnitPath"),
            CystAction::CopyUnitName => write!(f, "CopyUnitName"),
            CystAction::PageHelp => write!(f, "PageHelp"),
            CystAction::Refresh => write!(f, "Refresh"),
            CystAction::RefreshSilent => write!(f, "RefreshSilent"),
            CystAction::DismissToast => write!(f, "DismissToast"),
            CystAction::ActionMenu => write!(f, "ActionMenu"),
            CystAction::FilterMenu => write!(f, "FilterMenu"),
            CystAction::PreviewMenu => write!(f, "PreviewMenu"),
            CystAction::Confirm => write!(f, "Confirm"),
            CystAction::Prompt => write!(f, "Prompt"),
            CystAction::AcceptBackward => write!(f, "AcceptBackward"),
            CystAction::DaemonReload => write!(f, "DaemonReload"),
            CystAction::JumpRelated => write!(f, "JumpRelated"),
            CystAction::AuthFallback(_) => write!(f, "AuthFallback"),
            CystAction::RemoteEscalation(_) => write!(f, "RemoteEscalation"),
            CystAction::StartUnit => write!(f, "StartUnit"),
            CystAction::StopUnit => write!(f, "StopUnit"),
            CystAction::RestartUnit => write!(f, "RestartUnit"),
            CystAction::ReloadUnit => write!(f, "ReloadUnit"),
            CystAction::EnableUnit => write!(f, "EnableUnit"),
            CystAction::DisableUnit => write!(f, "DisableUnit"),
            CystAction::MaskUnit => write!(f, "MaskUnit"),
            CystAction::UnmaskUnit => write!(f, "UnmaskUnit"),
            CystAction::ResetFailedUnit => write!(f, "ResetFailedUnit"),
            CystAction::KillUnit => write!(f, "KillUnit"),
            CystAction::Noop => write!(f, "Noop"),
            CystAction::ToggleToastWrap => write!(f, "ToggleToastWrap"),
            CystAction::EnableToastRefresh => write!(f, "EnableToastRefresh"),
        }
    }
}

impl FromStr for CystAction {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if let Some(inner) = s
            .strip_prefix("SetScope(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return match parse_scope_filter(inner) {
                Some(scope) => Ok(CystAction::SetScope(scope)),
                None => Err(format!("Invalid scope filter: {inner}")),
            };
        }
        if let Some(inner) = s
            .strip_prefix("SetPreviewMode(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<PreviewMode>()
                .map(CystAction::SetPreviewMode)
                .map_err(|_| format!("Invalid preview mode: {inner}"));
        }
        if let Some(inner) = s
            .strip_prefix("CycleOption(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return inner
                .trim()
                .parse::<CycleOption>()
                .map(CystAction::CycleOption)
                .map_err(|_| format!("Invalid cycle option: {inner}"));
        }
        match s {
            "ApplyUnits" => Ok(CystAction::ApplyUnits(ServiceList::default())),
            "ApplyUnitFiles" => Ok(CystAction::ApplyUnitFiles(Vec::new())),
            "ApplyRuntimeInfo" => Ok(CystAction::ApplyRuntimeInfo(
                UnitId::default(),
                UnitRuntimeInfo::default(),
            )),
            "InvalidateUnits" => Ok(CystAction::InvalidateUnits(Vec::new())),
            "CycleScope" => Ok(CystAction::CycleScope),
            "CycleScopeChip" => Ok(CystAction::CycleScopeChip),
            "CycleSort" => Ok(CystAction::CycleSort),
            "FilterFailed" => Ok(CystAction::FilterFailed),
            "NextPreviewMode" => Ok(CystAction::NextPreviewMode),
            "PrevPreviewMode" => Ok(CystAction::PrevPreviewMode),
            "ShowUnitLogs" => Ok(CystAction::ShowUnitLogs),
            "ShowAllLogs" => Ok(CystAction::ShowAllLogs),
            "ShowKernelLogs" => Ok(CystAction::ShowKernelLogs),
            "ShowPreview" => Ok(CystAction::ShowPreview),
            "PageUnit" => Ok(CystAction::PageUnit),
            "EditUnit" => Ok(CystAction::EditUnit),
            "CopyUnitPath" => Ok(CystAction::CopyUnitPath),
            "CopyUnitName" => Ok(CystAction::CopyUnitName),
            "PageHelp" => Ok(CystAction::PageHelp),
            "Refresh" => Ok(CystAction::Refresh),
            "RefreshSilent" => Ok(CystAction::RefreshSilent),
            "DismissToast" => Ok(CystAction::DismissToast),
            "ActionMenu" => Ok(CystAction::ActionMenu),
            "FilterMenu" => Ok(CystAction::FilterMenu),
            "PreviewMenu" => Ok(CystAction::PreviewMenu),
            "Confirm" => Ok(CystAction::Confirm),
            "Prompt" => Ok(CystAction::Prompt),
            "AcceptBackward" => Ok(CystAction::AcceptBackward),
            "DaemonReload" => Ok(CystAction::DaemonReload),
            "JumpRelated" => Ok(CystAction::JumpRelated),
            "AuthFallback" => Ok(CystAction::AuthFallback(Vec::new())),
            "RemoteEscalation" => Ok(CystAction::RemoteEscalation(Vec::new())),
            "StartUnit" => Ok(CystAction::StartUnit),
            "StopUnit" => Ok(CystAction::StopUnit),
            "RestartUnit" => Ok(CystAction::RestartUnit),
            "ReloadUnit" => Ok(CystAction::ReloadUnit),
            "EnableUnit" => Ok(CystAction::EnableUnit),
            "DisableUnit" => Ok(CystAction::DisableUnit),
            "MaskUnit" => Ok(CystAction::MaskUnit),
            "UnmaskUnit" => Ok(CystAction::UnmaskUnit),
            "ResetFailedUnit" => Ok(CystAction::ResetFailedUnit),
            "KillUnit" => Ok(CystAction::KillUnit),
            "Noop" => Ok(CystAction::Noop),
            "ToggleToastWrap" => Ok(CystAction::ToggleToastWrap),
            "EnableToastRefresh" => Ok(CystAction::EnableToastRefresh),
            // An empty error lets matchmaker's builtin action grammar take over.
            _ => Err(String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CystAction;
    use crate::tui::state::CycleOption;
    use matchmaker::Action;
    use std::str::FromStr;

    #[test]
    fn cycle_option_parses_snake_case_names() {
        let action = Action::<CystAction>::from_str("CycleOption(log_order)").unwrap();
        assert!(matches!(
            action,
            Action::Custom(CystAction::CycleOption(CycleOption::LogOrder))
        ));
        assert_eq!(action.to_string(), "CycleOption(log_order)");
    }

    #[test]
    fn unknown_names_fall_through_to_builtin_actions() {
        assert!(matches!(
            Action::<CystAction>::from_str("NextColumn").unwrap(),
            Action::NextColumn
        ));
        assert!(matches!(
            Action::<CystAction>::from_str("Help").unwrap(),
            Action::Help(_)
        ));
        assert!(matches!(
            Action::<CystAction>::from_str("Noop").unwrap(),
            Action::Custom(CystAction::Noop)
        ));
    }
}
