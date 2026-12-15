//! Async unit-mutation runner and verification helper.
//!
//! Mutations run off the render thread. A `PERSIST` toast tracks the
//! in-flight operation; completion retires it and leaves a `SUSTAINED`
//! success/error toast, then triggers a silent units/unit-files refresh.
//! Interactive fallbacks are handed back to the render thread through
//! `CystAction::AuthFallback`, which stages `ExecuteAction::AuthFallback`.

use crate::{
    backend::{
        auth::{self, AuthOutcome, UnitOp, UnitOrScope},
        model::{UnitId, UnitScope},
        systemctl,
    },
    tui::{
        action::CystAction,
        state::{GLOBAL, TOAST, ToastStyle, VIEW},
    },
};

fn target_summary(target: &UnitOrScope) -> (usize, String) {
    match target {
        UnitOrScope::Unit(unit) => (1, unit.name.clone()),
        UnitOrScope::Units(units) => match units.as_slice() {
            [] => (0, "no units".to_string()),
            [unit] => (1, unit.name.clone()),
            units => (units.len(), format!("{} units", units.len())),
        },
        UnitOrScope::Scope(scope) => (
            1,
            match scope {
                UnitScope::System => "system daemon".to_string(),
                UnitScope::User => "user daemon".to_string(),
            },
        ),
    }
}

fn spawn_op(op: UnitOp, target: UnitOrScope) {
    let (count, summary) = target_summary(&target);
    if count == 0 {
        TOAST::notice(ToastStyle::Warning, "No unit selected");
        return;
    }
    let progress = format!("{} {summary}…", op.progress_label());
    TOAST::persist("Mutation", progress);

    let backend = GLOBAL::backend();
    let auth_cfg = GLOBAL::cfg().auth.clone();
    let auto_daemon_reload = GLOBAL::cfg().units.auto_daemon_reload;
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        TOAST::retire("Mutation");
        TOAST::notice(ToastStyle::Error, "No async runtime for mutation");
        return;
    };
    let op_for_task = op.clone();
    handle.spawn(async move {
        let outcome = auth::execute_op(
            backend,
            op_for_task.clone(),
            target,
            &auth_cfg,
            auto_daemon_reload,
        )
        .await;
        TOAST::retire("Mutation");
        match outcome {
            AuthOutcome::Done => {
                TOAST::SUSTAINED.replace(
                    ToastStyle::Success,
                    op_for_task.completion_label(),
                    summary,
                );
                GLOBAL::send_action(CystAction::RefreshSilent);
            }
            AuthOutcome::NeedsInteractiveFallback {
                argv_per_unit_or_scope,
            } => {
                GLOBAL::send_action(CystAction::AuthFallback(argv_per_unit_or_scope));
            }
            AuthOutcome::NeedsRemoteConfirmation {
                argv_per_unit_or_scope,
            } => {
                GLOBAL::send_action(CystAction::RemoteEscalation(argv_per_unit_or_scope));
            }
            AuthOutcome::Failed(err) => {
                TOAST::SUSTAINED.notice(
                    ToastStyle::Error,
                    format!(
                        "Failed to {} {summary}: {err:#}",
                        op_for_task.action_verb()
                    ),
                );
            }
        }
    });
}

/// Run `op` against a set of units.
pub fn start_units_op(op: UnitOp, units: Vec<UnitId>) {
    spawn_op(op, UnitOrScope::Units(units));
}

/// Reload the manager for the active scope(s).
pub fn start_daemon_reload() {
    let scopes = VIEW::scope().scopes();
    if scopes.is_empty() {
        return;
    }
    TOAST::persist("Mutation", "Reloading daemon…");
    let backend = GLOBAL::backend();
    let auth_cfg = GLOBAL::cfg().auth.clone();
    let auto_daemon_reload = GLOBAL::cfg().units.auto_daemon_reload;
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        TOAST::retire("Mutation");
        TOAST::notice(ToastStyle::Error, "No async runtime for mutation");
        return;
    };
    let skip_user_failure = scopes.len() > 1;
    handle.spawn(async move {
        let mut fallback: Vec<Vec<String>> = Vec::new();
        for scope in scopes {
            let outcome = auth::execute_op(
                backend,
                UnitOp::DaemonReload(scope),
                scope,
                &auth_cfg,
                auto_daemon_reload,
            )
            .await;
            match outcome {
                AuthOutcome::Done => {}
                AuthOutcome::NeedsInteractiveFallback {
                    argv_per_unit_or_scope,
                } => fallback.extend(argv_per_unit_or_scope),
                AuthOutcome::NeedsRemoteConfirmation {
                    argv_per_unit_or_scope,
                } => {
                    GLOBAL::send_action(CystAction::RemoteEscalation(argv_per_unit_or_scope));
                    TOAST::retire("Mutation");
                    return;
                }
                AuthOutcome::Failed(err) => {
                    if skip_user_failure && scope == UnitScope::User {
                        log::debug!("Skipping user daemon reload: {err:#}");
                        continue;
                    }
                    TOAST::retire("Mutation");
                    TOAST::SUSTAINED.notice(
                        ToastStyle::Error,
                        format!("Daemon reload failed: {err:#}"),
                    );
                    return;
                }
            }
        }
        TOAST::retire("Mutation");
        if fallback.is_empty() {
            TOAST::SUSTAINED.replace(ToastStyle::Success, "Reloaded", "daemon");
            GLOBAL::send_action(CystAction::RefreshSilent);
        } else {
            GLOBAL::send_action(CystAction::AuthFallback(fallback));
        }
    });
}

fn summarize_verify(output: &str) -> String {
    let lines: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .collect();
    let joined = lines.join("; ");
    if joined.chars().count() > 200 {
        format!("{}…", joined.chars().take(200).collect::<String>())
    } else {
        joined
    }
}

/// Run `systemd-analyze verify` in the background and toast any warnings or
/// errors.
pub fn verify_unit_async(unit: UnitId) {
    let name = unit.name.clone();
    let backend = GLOBAL::backend();
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        TOAST::notice(ToastStyle::Error, "No async runtime for verify");
        return;
    };
    handle.spawn(async move {
        let result =
            tokio::task::spawn_blocking(move || systemctl::verify_unit(backend, &unit)).await;
        match result {
            Ok(Ok((true, output))) if output.trim().is_empty() => {
                TOAST::SUSTAINED.replace(ToastStyle::Success, "Verified", name);
            }
            Ok(Ok((true, output))) => {
                TOAST::SUSTAINED.replace(
                    ToastStyle::Warning,
                    format!("verify {name}"),
                    summarize_verify(&output),
                );
            }
            Ok(Ok((false, output))) => {
                TOAST::SUSTAINED.replace(
                    ToastStyle::Error,
                    format!("verify {name}"),
                    summarize_verify(&output),
                );
            }
            Ok(Err(err)) => {
                TOAST::SUSTAINED.replace(
                    ToastStyle::Error,
                    format!("verify {name}"),
                    format!("{err:#}"),
                );
            }
            Err(err) => {
                TOAST::SUSTAINED.replace(
                    ToastStyle::Error,
                    format!("verify {name}"),
                    format!("task failed ({err})"),
                );
            }
        }
    });
}
