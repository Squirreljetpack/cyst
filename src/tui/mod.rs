pub mod action;
pub mod binds;
pub mod columns;
pub mod execute;
pub mod footer;
pub mod mutations;
pub mod overlays;
pub mod previewer;
pub mod state;
pub mod status;

pub use columns::UnitItem;

/// Active `[styles]` configuration, falling back to [`DEFAULT_STYLES`] before `GLOBAL::init`.
pub fn styles() -> &'static crate::config::StyleConfig {
    GLOBAL::try_cfg()
        .map(|cfg| &cfg.styles)
        .unwrap_or(&crate::config::styles::DEFAULT_STYLES)
}

use std::{sync::Arc, time::Duration};

use crossterm::event::MouseButton;
use futures::StreamExt;
use matchmaker::{
    Actions, MatchError, Matchmaker, PickOptions,
    action::Action as MMAction,
    binds::{Trigger, key},
    config::TerminalConfig,
    event::{EventLoop, RenderSender},
    message::{Event, Interrupt},
    render::{ClickTarget, MMState},
};

use crate::{
    backend::{
        Backend,
        auth::UnitOp,
        dbus::{self, ServiceList, fetch_unit_files, fetch_units},
        model::{ScopeFilter, UnitId, UnitRecord, UnitScope},
    },
    cli::{Fullscreen, GlobalOpts, UnitState},
    clipboard,
    config::{AppConfig, MMConfig},
    tui::{
        action::CystAction,
        execute::{ExecuteAction, ExecutePayload},
        overlays::{
            OverlayId,
            action_menu::ActionMenuOverlay,
            confirm::{ConfirmOverlay, ConfirmPrompt},
            filter::FilterOverlay,
            preview_menu::PreviewMenuOverlay,
            prompt::PromptOverlay,
            signal_menu::SignalMenuOverlay,
        },
        previewer::Previewer,
        state::{
            ActivationFilter, CycleOption, EnablementFilter, FilterState, GLOBAL,
            JournalSourceMode, LoadFilter, LogTurn, PendingCursorJump, STORE,
            toast::{TOAST, ToastStyle},
            units::UNITS,
            view::{PreviewMode, VIEW},
        },
    },
};

/// Optional test/runtime overrides for [`run_with`].
pub struct TuiHooks {
    /// Override the matchmaker `[tui]` config (e.g. `IoStream::Test`).
    pub tui: Option<TerminalConfig>,
    /// Run the event loop without a crossterm input stream.
    pub event_loop_optional: bool,
    /// Seed units before the first frame (tests use this to avoid D-Bus).
    pub initial_units: Vec<UnitRecord>,
    /// Fetch loaded units and unit files from systemd in the background.
    pub fetch: bool,
    /// Fetch lazy per-unit runtime info for the footer.
    pub fetch_runtime: bool,
    /// Called just before `pick` with the render channel (test quit hook).
    pub on_start: Option<Box<dyn Fn(RenderSender<CystAction>) + Send + Sync>>,
}

impl Default for TuiHooks {
    fn default() -> Self {
        Self {
            tui: None,
            event_loop_optional: false,
            initial_units: Vec::new(),
            fetch: true,
            fetch_runtime: true,
            on_start: None,
        }
    }
}

enum RunMode {
    Normal,
    Picker(Option<FilterState>),
}

enum PickOutcome {
    Accepted(Vec<UnitId>),
    Exited(i32),
}

/// Interactive TUI entry point.
pub async fn run(
    opts: GlobalOpts,
    cfg: AppConfig,
    mm_cfg: MMConfig,
    backend: Arc<Backend>,
) -> anyhow::Result<i32> {
    match run_inner(
        opts,
        cfg,
        mm_cfg,
        TuiHooks::default(),
        RunMode::Normal,
        backend,
    )
    .await?
    {
        PickOutcome::Accepted(items) => {
            for id in items {
                println!("{}", id.name);
            }
            Ok(0)
        }
        PickOutcome::Exited(code) => Ok(code),
    }
}

/// Picker-first entry point: Enter accepts the current selection and returns
/// the chosen unit ids, or `None` when the picker is cancelled.
pub async fn run_picker(
    opts: GlobalOpts,
    cfg: AppConfig,
    mm_cfg: MMConfig,
    prefilter: Option<FilterState>,
    backend: Arc<Backend>,
) -> anyhow::Result<Option<Vec<UnitId>>> {
    match run_inner(
        opts,
        cfg,
        mm_cfg,
        TuiHooks::default(),
        RunMode::Picker(prefilter),
        backend,
    )
    .await?
    {
        PickOutcome::Accepted(items) => Ok(Some(items)),
        PickOutcome::Exited(_) => Ok(None),
    }
}

#[derive(Clone)]
struct TuiCtx {
    patterns: Vec<String>,
    fetch_runtime: bool,
}

#[derive(Debug, Clone)]
struct PendingSortToast(String);

pub async fn run_with(
    opts: GlobalOpts,
    cfg: AppConfig,
    mm_cfg: MMConfig,
    hooks: TuiHooks,
) -> anyhow::Result<i32> {
    let backend = Arc::new(Backend::new());
    match run_inner(opts, cfg, mm_cfg, hooks, RunMode::Normal, backend).await? {
        PickOutcome::Accepted(items) => {
            for id in items {
                println!("{}", id.name);
            }
            Ok(0)
        }
        PickOutcome::Exited(code) => Ok(code),
    }
}

async fn run_inner(
    opts: GlobalOpts,
    cfg: AppConfig,
    mut mm_cfg: MMConfig,
    mut hooks: TuiHooks,
    mode: RunMode,
    backend: Arc<Backend>,
) -> anyhow::Result<PickOutcome> {
    let is_picker = matches!(mode, RunMode::Picker(_));
    let is_remote = backend.is_remote();
    let host_label = backend.remote_host().unwrap_or("local").to_string();

    mm_cfg = mm_cfg.normalized(cfg.ui.state_display);

    match opts.fullscreen {
        Fullscreen::True => {
            mm_cfg.tui.layout = None;
            if mm_cfg.render.ui.reverse.is_none() {
                mm_cfg.render.ui.reverse = Some(false);
            }
        }
        Fullscreen::False => {
            mm_cfg.tui.layout.get_or_insert_with(Default::default);
        }
        Fullscreen::Reverse => {
            mm_cfg.tui.layout = None;
            mm_cfg.render.ui.reverse = Some(true);
        }
        Fullscreen::Auto => {}
    }
    if let Some(tui) = hooks.tui.take() {
        mm_cfg.tui = tui;
    }
    if is_remote {
        mm_cfg.render.ui.frame.border_style = cfg.styles.remote_border;
    }

    let mut merged_binds = binds::merge_binds(mm_cfg.binds.clone());
    if is_picker {
        merged_binds.shift_remove(&Trigger::from(key!(enter)));
        merged_binds.insert(key!(enter).into(), Actions::from(MMAction::Accept));
    }
    let binds_for_loop = merged_binds.clone();
    mm_cfg.binds = merged_binds;

    let mut event_loop = EventLoop::with_binds(binds_for_loop)
        .with_tick_rate(mm_cfg.render.ui.tick_rate)
        .with_mouse_events(mm_cfg.render.ui.mouse_events)
        .with_scroll_debounce(mm_cfg.render.ui.mouse_scroll_debounce_ms);
    if hooks.event_loop_optional {
        event_loop = event_loop.as_optional();
    }
    let binds_ptr = event_loop.get_binds_ptr();
    let bind_tx = event_loop.bind_controller();
    let event_controller = event_loop.controller();
    let previewer = Previewer::new(event_controller);
    let preview_view = previewer.view();
    clipboard::init(mm_cfg.tui.osc52, mm_cfg.tui.copy_trailing_newline);

    let worker = columns::build_worker(&cfg, &mm_cfg);
    let mut mm = Matchmaker::new(worker, |state: &mut MMState<'_, UnitItem, ()>| {
        state.map_selected_to_vec(|_, item| item.clone())
    });

    mm.config_render(mm_cfg.render.clone());
    mm.config_tui(mm_cfg.tui.clone());

    let fetch_patterns = opts
        .types
        .iter()
        .map(|kind| format!("*.{}", kind.extension()))
        .collect::<Vec<_>>();

    let scope = if opts.user {
        ScopeFilter::User
    } else if opts.system {
        ScopeFilter::System
    } else {
        match cfg.units.default_scope {
            crate::config::DefaultScope::All => ScopeFilter::All,
            crate::config::DefaultScope::System => ScopeFilter::System,
            crate::config::DefaultScope::User => ScopeFilter::User,
        }
    };

    VIEW::init(&cfg);
    if let RunMode::Picker(Some(filter)) = &mode {
        VIEW::with_mut(|view| view.filter = filter.clone());
    }
    VIEW::with_mut(|view| {
        view.is_remote = is_remote;
        view.host_label = host_label;
        view.scope = scope;
        if !opts.types.is_empty() {
            view.filter
                .set_types_from_names(opts.types.iter().map(|kind| kind.extension()));
        }
        for state in &opts.state {
            match state {
                UnitState::Failed => {
                    view.filter.failed_only = true;
                    view.filter.activation.insert(ActivationFilter::Failed);
                    view.filter.activation.insert(ActivationFilter::Pending);
                }
                UnitState::Active => {
                    view.filter.activation.insert(ActivationFilter::Active);
                }
                UnitState::Inactive => {
                    view.filter.activation.insert(ActivationFilter::Inactive);
                }
                UnitState::Enabled => {
                    view.filter.enablement.insert(EnablementFilter::Enabled);
                }
                UnitState::Disabled => {
                    view.filter.enablement.insert(EnablementFilter::Disabled);
                }
                UnitState::Static => {
                    view.filter.enablement.insert(EnablementFilter::Static);
                }
                UnitState::Masked => {
                    view.filter.enablement.insert(EnablementFilter::Masked);
                }
                UnitState::Loaded => {
                    view.filter.load.insert(LoadFilter::Loaded);
                }
                UnitState::NotFound => {
                    view.filter.load.insert(LoadFilter::NotFound);
                    view.filter.show_not_found = true;
                }
            }
        }
    });
    UNITS::init(hooks.initial_units.clone());

    let fetch_runtime = hooks.fetch_runtime;

    mm.register_event_handler(Event::CursorChange, move |state, _| {
        TOAST::clear_sustained(VIEW::toast_auto_refresh());
        if let Some(PendingSortToast(label)) = STORE::take::<PendingSortToast>() {
            TOAST::replace(ToastStyle::Warning, "sort", label);
        }
        footer::on_cursor_change(state, fetch_runtime);
    });
    mm.register_event_handler(Event::Synced, |state, _| {
        if let Some(PendingSortToast(label)) = STORE::take::<PendingSortToast>() {
            TOAST::replace(ToastStyle::Warning, "sort", label);
        }
        columns::restore_pending_selections(state);
        apply_pending_cursor_jump(state);
        status::update_status(state);
        footer::update_footer(state);
    });
    mm.register_event_handler(Event::SelectionChange, |state, _| {
        status::update_status(state);
    });
    mm.register_event_handler(Event::QueryChange, |state, _| {
        let query_empty = state.picker_ui.query.input().trim().is_empty();
        columns::adjust_stability(&mut state.picker_ui.worker, query_empty);
    });
    mm.register_event_handler(Event::Clicked, |state, _| {
        let Some(click) = state.click() else {
            return;
        };
        let overlay = state.overlay_index();
        if click.button == MouseButton::Left
            && overlay.is_none()
            && let ClickTarget::Toast { pos: Some(pos) } = click.target
            && pos.y == 0
        {
            let inner_w = state.ui.toast.inner_area().width;
            let host_w =
                ratatui::text::Span::raw(format!("[{}]", VIEW::host_label())).width() as u16;
            if host_w > 0 && inner_w > 0 && pos.x >= inner_w.saturating_sub(host_w) {
                // Only dismiss if a toast (unprefixed info line) is currently shown.
                let showing_info = matchmaker::ui::toast::with_log(|entries| {
                    entries.iter().any(|e| e.prefix.content.is_empty())
                });
                if showing_info {
                    VIEW::set_toast_auto_refresh(false);
                    VIEW::cancel_runtime_fetch();
                    TOAST::dismiss();
                    status::update_status(state);
                }
            }
            return;
        }
        if click.button != MouseButton::Right {
            return;
        }
        match &click.target {
            ClickTarget::Results { .. } if overlay.is_none() => {
                GLOBAL::send_action(CystAction::ActionMenu);
            }
            ClickTarget::Toast { .. } if overlay.is_none() => {
                GLOBAL::send_action(CystAction::FilterMenu);
            }
            ClickTarget::Preview => {
                if overlay.is_some() && overlay != Some(OverlayId::PreviewMenu.index()) {
                    return;
                }
                GLOBAL::send_action(CystAction::PreviewMenu);
            }
            _ => {}
        }
    });

    {
        let previewer = previewer.clone();
        mm.register_event_handler(
            Event::CursorChange | Event::PreviewChange,
            move |state, _| {
                if state.contains(Event::PreviewSet) {
                    return;
                }
                if state.preview_set_payload.is_some() && !state.contains(Event::CursorChange) {
                    return;
                }
                state.preview_set_payload = None;
                previewer.refresh(state);
            },
        );
    }
    {
        let previewer = previewer.clone();
        mm.register_event_handler(Event::Synced, move |state, _| {
            if state.contains(Event::PreviewSet) || state.preview_set_payload.is_some() {
                return;
            }
            previewer.refresh(state);
        });
    }
    {
        let previewer = previewer.clone();
        mm.register_event_handler(Event::PreviewSet, move |state, _| {
            match state.preview_set_payload() {
                Some(Err(text)) => {
                    if let Some(preview) = state.preview_ui.as_mut() {
                        preview.show(true);
                        preview.config.frame.title = "help".to_string();
                    }
                    let text = if text.to_string().trim().is_empty() {
                        previewer::help_text()
                    } else {
                        text
                    };
                    previewer.show_text(text);
                }
                Some(Ok(_)) => {
                    state.preview_set_payload = None;
                    previewer.refresh(state);
                }
                None => previewer.refresh(state),
            }
        });
    }
    let ctx = TuiCtx {
        patterns: fetch_patterns,
        fetch_runtime,
    };
    let reload_patterns = ctx.patterns.clone();
    let reload_previewer = previewer.clone();
    mm.register_interrupt_handler(Interrupt::Reload, move |state| {
        state.clear_interrupt();
        columns::repopulate(state);
        spawn_fetch(VIEW::scope(), reload_patterns.clone());
        reload_previewer.refresh(state);
    });
    mm.register_interrupt_handler(Interrupt::Execute, |state| {
        state.clear_interrupt();
        if let Some(payload) = STORE::take::<ExecutePayload>() {
            execute::handle(payload);
        }
    });

    let overlay_frame = mm_cfg.overlay.frame.clone();
    let mut options = PickOptions::new()
        .event_loop(event_loop)
        .preview(preview_view)
        .overlay_config(mm_cfg.overlay.clone())
        .ext_handler({
            let ctx = ctx.clone();
            let previewer = previewer.clone();
            move |action, state| handle_action(action, state, &ctx, &previewer)
        })
        .ext_aliaser(|action: MMAction<CystAction>, state| {
            match &action {
                MMAction::HideColumn(Some(name)) if name == "type" => {
                    columns::set_type_column_hidden(true);
                }
                MMAction::HideColumn(None) if state.picker_ui.active_column_index() == 2 => {
                    columns::set_type_column_hidden(true);
                }
                MMAction::UnhideColumn(Some(name)) if name == "type" => {
                    columns::set_type_column_hidden(false);
                }
                _ => {}
            }
            let overlay_open = state.overlay_index().is_some();
            let action = match action {
                MMAction::Custom(CystAction::ActionMenu) if overlay_open => MMAction::Accept,
                MMAction::Custom(CystAction::ActionMenu) => {
                    MMAction::Overlay(OverlayId::ActionMenu.index())
                }
                MMAction::Custom(CystAction::FilterMenu) if !overlay_open => {
                    MMAction::Overlay(OverlayId::Filter.index())
                }
                MMAction::Custom(CystAction::PreviewMenu) if !overlay_open => {
                    MMAction::Overlay(OverlayId::PreviewMenu.index())
                }
                MMAction::Custom(CystAction::Confirm) if !overlay_open => {
                    MMAction::Overlay(OverlayId::Confirm.index())
                }
                MMAction::Custom(CystAction::Prompt) if !overlay_open => {
                    MMAction::Overlay(OverlayId::Prompt.index())
                }
                other => other,
            };
            if !overlay_open {
                TOAST::clear_on_cursor_move(&action, VIEW::toast_auto_refresh());
            }
            Actions::from(action)
        })
        .initializer({
            move |state| {
                columns::repopulate(state);
                status::update_status(state);
                footer::update_footer(state);
            }
        });

    let render_tx = options.render_tx();

    GLOBAL::init(backend, render_tx.clone(), cfg, mm_cfg, binds_ptr, bind_tx);

    options = options
        .overlay(ActionMenuOverlay::new(overlay_frame.clone()))
        .overlay(SignalMenuOverlay::new(overlay_frame.clone()))
        .overlay(FilterOverlay::new(overlay_frame.clone()))
        .overlay(PreviewMenuOverlay::new(overlay_frame.clone()))
        .overlay(ConfirmOverlay::new(overlay_frame.clone()))
        .overlay(PromptOverlay::new(overlay_frame));

    if hooks.fetch {
        spawn_fetch(scope, ctx.patterns.clone());
        spawn_signal_listeners(scope, ctx.patterns.clone());
        spawn_fallback_poll(GLOBAL::cfg().ui.refresh_interval_secs);
    }

    if let Some(on_start) = hooks.on_start.take() {
        on_start(render_tx);
    }

    let result = mm.pick(options).await;
    previewer.shutdown();
    TOAST::clear_info();
    TOAST::clear_sustained(false);

    let outcome = match result {
        Ok(items) => {
            let ids = items.into_iter().map(|item| item.id).collect();
            PickOutcome::Accepted(ids)
        }
        Err(MatchError::Abort(code)) => PickOutcome::Exited(code),
        Err(MatchError::Become(code)) => PickOutcome::Exited(code as i32),
        Err(MatchError::NoMatch) => PickOutcome::Exited(22),
        Err(MatchError::EventLoopClosed) => PickOutcome::Exited(125),
        Err(MatchError::TUIError(err)) => {
            log::error!("TUI error: {err}");
            PickOutcome::Exited(2)
        }
        Err(err) => {
            log::error!("TUI failed: {err}");
            PickOutcome::Exited(2)
        }
    };
    Ok(outcome)
}

fn spawn_fetch(scope: ScopeFilter, patterns: Vec<String>) {
    let backend = GLOBAL::backend();

    tokio::spawn(async move {
        match fetch_units(backend, scope, &patterns).await {
            Ok(list) => GLOBAL::send_action(CystAction::ApplyUnits(list)),
            Err(err) => {
                log::warn!("Failed to fetch units: {err:#}");
                TOAST::remove("Refresh");
                TOAST::notice(ToastStyle::Error, format!("Failed to load units: {err}"));
            }
        }

        match fetch_unit_files(backend, scope, &patterns).await {
            Ok(files) => GLOBAL::send_action(CystAction::ApplyUnitFiles(files)),
            Err(err) => {
                log::warn!("Failed to fetch unit files: {err:#}");
            }
        }
    });
}

fn is_unit_signal(msg: &zbus::Message) -> bool {
    msg.header().member().is_some_and(|member| {
        matches!(
            member.as_str(),
            "JobRemoved" | "UnitNew" | "UnitRemoved" | "Reloading"
        )
    })
}

fn spawn_signal_listeners(scope: ScopeFilter, patterns: Vec<String>) {
    if !GLOBAL::cfg().ui.use_dbus_signals {
        return;
    }
    for unit_scope in scope.scopes() {
        let patterns = patterns.clone();
        tokio::spawn(async move {
            if let Err(err) = listen_scope_signals(unit_scope, patterns).await {
                log::warn!(
                    "D-Bus signal subscription failed for {unit_scope:?}; relying on polling: {err:#}"
                );
            }
        });
    }
}

async fn listen_scope_signals(unit_scope: UnitScope, patterns: Vec<String>) -> anyhow::Result<()> {
    let backend = GLOBAL::backend();
    let mut stream = dbus::subscribe_unit_signals(backend, unit_scope).await?;
    loop {
        loop {
            let Some(message) = stream.next().await else {
                return Ok(());
            };
            let message = message?;
            if is_unit_signal(&message) {
                break;
            }
        }
        loop {
            match tokio::time::timeout(Duration::from_millis(150), stream.next()).await {
                Err(_) => break,
                Ok(Some(Ok(message))) => {
                    if is_unit_signal(&message) {
                        continue;
                    }
                }
                Ok(Some(Err(err))) => log::debug!("systemd signal stream error: {err}"),
                Ok(None) => return Ok(()),
            }
        }
        let filter = match unit_scope {
            UnitScope::System => ScopeFilter::System,
            UnitScope::User => ScopeFilter::User,
        };
        match fetch_units(backend, filter, &patterns).await {
            Ok(list) => GLOBAL::send_action(CystAction::ApplyUnits(list)),
            Err(err) => log::debug!("Signal refresh failed for {unit_scope:?}: {err:#}"),
        }
    }
}

fn spawn_fallback_poll(interval_secs: u64) {
    if interval_secs == 0 {
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        loop {
            interval.tick().await;
            GLOBAL::send_action(CystAction::RefreshSilent);
        }
    });
}

fn update_crosses_filter(changed: &[UnitId]) -> bool {
    if changed.is_empty() {
        return false;
    }
    let filter = VIEW::filter();
    let scope = VIEW::scope();
    UNITS::with(|store| {
        changed.iter().any(|id| {
            let should_include = store
                .get(id)
                .is_some_and(|record| scope.includes(record.id.scope) && filter.includes(record));
            should_include != store.row_for(id).is_some()
        })
    })
}

fn apply_store_update(
    state: &mut MMState<'_, UnitItem, ()>,
    update: crate::tui::state::StoreUpdate,
) {
    if update.requery || update_crosses_filter(&update.changed) {
        columns::requery(state);
    } else {
        columns::invalidate_unit_rows(state, &update.changed);
    }
    status::update_status(state);
    footer::update_footer(state);
}

fn apply_units(state: &mut MMState<'_, UnitItem, ()>, list: ServiceList) {
    let update = UNITS::apply_loaded_units(list);
    apply_store_update(state, update);
}

fn apply_unit_files(state: &mut MMState<'_, UnitItem, ()>, files: Vec<UnitRecord>) {
    let update = UNITS::apply_unit_files(files);
    apply_store_update(state, update);
}

fn current_unit_id(state: &MMState<'_, UnitItem, ()>) -> Option<UnitId> {
    state.current_raw().map(|item| item.id.clone())
}

fn set_scope_column_visible(state: &mut MMState<'_, UnitItem, ()>, visible: bool) {
    let results = &mut state.picker_ui.results;
    if visible {
        if results.hidden_cols().contains(0) {
            let old = results.config.width_overrides.clone();
            results.hc_unset(0);
            let vcols = results.vcols();
            let mut overrides = Vec::with_capacity(vcols);
            overrides.push(4);
            overrides.extend(old.into_iter().take(vcols.saturating_sub(1)));
            overrides.resize(vcols, 0);
            results.config.width_overrides = overrides;
        }
    } else if !results.hidden_cols().contains(0) {
        if !results.config.width_overrides.is_empty() {
            results.config.width_overrides.remove(0);
        }
        results.hc_set(0);
    }
    results.set_dirty();
}

fn stage_page_logs(
    state: &mut MMState<'_, UnitItem, ()>,
    source: JournalSourceMode,
    require_unit: bool,
) {
    let unit = if let Some(unit) = current_unit_id(state) {
        unit
    } else if require_unit {
        TOAST::notice(ToastStyle::Warning, "No unit selected");
        return;
    } else {
        let scope = VIEW::scope()
            .scopes()
            .into_iter()
            .next()
            .unwrap_or(UnitScope::System);
        UnitId::new("", scope)
    };
    STORE::set(ExecutePayload::logs(unit, source));
    state.set_interrupt(Interrupt::Execute, String::new());
}

fn handle_action(
    action: CystAction,
    state: &mut MMState<'_, UnitItem, ()>,
    ctx: &TuiCtx,
    previewer: &Previewer,
) {
    match action {
        CystAction::ApplyUnits(list) => {
            apply_units(state, list);
            TOAST::remove("Refresh");
        }
        CystAction::ApplyUnitFiles(files) => apply_unit_files(state, files),
        CystAction::ApplyRuntimeInfo(id, info) => {
            UNITS::set_runtime_info(&id, info);
            if update_crosses_filter(std::slice::from_ref(&id)) {
                columns::requery(state);
            } else {
                columns::invalidate_unit_rows(state, std::slice::from_ref(&id));
            }
            if state.current_raw().is_some_and(|item| item.id == id) {
                footer::update_footer(state);
            }
        }
        CystAction::InvalidateUnits(ids) => {
            columns::invalidate_unit_rows(state, &ids);
            if state
                .current_raw()
                .is_some_and(|item| ids.contains(&item.id))
            {
                footer::update_footer(state);
            }
            status::update_status(state);
        }
        CystAction::CycleScope => {
            VIEW::cycle_scope();
            columns::requery(state);
            status::update_status(state);
        }
        CystAction::CycleScopeChip => {
            let scope = VIEW::scope();
            let visible = !state.picker_ui.results.hidden_cols().contains(0);
            let (new_scope, new_visible) = match (scope, visible) {
                (ScopeFilter::All, false) => (ScopeFilter::System, false),
                (ScopeFilter::System, _) => (ScopeFilter::User, false),
                (ScopeFilter::User, _) => (ScopeFilter::All, true),
                (ScopeFilter::All, true) => (ScopeFilter::All, false),
            };
            VIEW::set_scope(new_scope);
            set_scope_column_visible(state, new_visible);
            columns::requery(state);
            status::update_status(state);
        }
        CystAction::SetScope(scope) => {
            VIEW::set_scope(scope);
            columns::requery(state);
            status::update_status(state);
        }
        CystAction::CycleSort => {
            let sort = VIEW::cycle_sort();
            columns::requery(state);
            STORE::set(PendingSortToast(sort.to_string()));
        }
        CystAction::FilterFailed => {
            VIEW::with_filter_mut(|filter| filter.toggle_failed());
            columns::requery(state);
            status::update_status(state);
        }
        CystAction::NextPreviewMode => {
            state.preview_set_payload = None;
            let mode = VIEW::next_preview_mode();
            previewer.refresh(state);
            status::update_status(state);
            TOAST::replace(ToastStyle::Info, "preview", mode.to_string());
        }
        CystAction::PrevPreviewMode => {
            state.preview_set_payload = None;
            let mode = VIEW::prev_preview_mode();
            previewer.refresh(state);
            status::update_status(state);
            TOAST::replace(ToastStyle::Info, "preview", mode.to_string());
        }
        CystAction::SetPreviewMode(mode) => {
            state.preview_set_payload = None;
            VIEW::set_preview_mode(mode);
            previewer.refresh(state);
            status::update_status(state);
            TOAST::replace(ToastStyle::Info, "preview", mode.to_string());
        }
        CystAction::CycleOption(option) => {
            let turn = STORE::take::<LogTurn>().unwrap_or(LogTurn::Next);
            VIEW::cycle_option(option, turn);
            if option == CycleOption::Footer {
                let mode = VIEW::footer_mode();
                footer::update_footer(state);
                if mode == crate::config::FooterMode::Hidden {
                    TOAST::replace(ToastStyle::Info, "footer", "hidden");
                }
                return;
            }
            if VIEW::preview_mode() == PreviewMode::Logs {
                previewer.refresh(state);
            }
            match option {
                CycleOption::Footer => unreachable!(),
                CycleOption::LogOrder => {
                    TOAST::replace(
                        ToastStyle::Info,
                        "log order",
                        VIEW::journal_order().to_string(),
                    );
                }
                CycleOption::LogBoot => {
                    TOAST::replace(ToastStyle::Info, "log boot", VIEW::journal_boot().label());
                }
                CycleOption::LogPriority => {
                    let label = match VIEW::journal_priority() {
                        crate::config::DefaultPriority::All => "all",
                        crate::config::DefaultPriority::Warning => "warn+",
                        crate::config::DefaultPriority::Err => "err+",
                    };
                    TOAST::replace(ToastStyle::Info, "log priority", label);
                }
                CycleOption::LogColor => {
                    TOAST::replace(
                        ToastStyle::Info,
                        "log color",
                        if VIEW::journal_color() {
                            "true"
                        } else {
                            "false"
                        },
                    );
                }
                CycleOption::LogLines | CycleOption::LogAfter | CycleOption::LogBefore => {}
            }
        }
        CystAction::ShowUnitLogs => stage_page_logs(state, JournalSourceMode::Unit, true),
        CystAction::ShowAllLogs => stage_page_logs(state, JournalSourceMode::All, false),
        CystAction::ShowKernelLogs => stage_page_logs(state, JournalSourceMode::Kernel, false),
        CystAction::ShowPreview => {
            let text = if let Some(Err(payload)) = state.preview_set_payload() {
                if payload.to_string().trim().is_empty() {
                    previewer::help_text()
                } else {
                    payload
                }
            } else if let Some(text) = previewer.current_text() {
                text
            } else {
                TOAST::notice(ToastStyle::Warning, "No preview available");
                return;
            };
            let ansi = matchmaker::utils::text_to_ansi(&text);
            STORE::set(ExecutePayload::preview_text(ansi));
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        CystAction::PageUnit => {
            let Some(unit) = current_unit_id(state) else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return;
            };
            STORE::set(ExecutePayload::new(ExecuteAction::PageUnit, unit));
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        CystAction::EditUnit => {
            let Some(unit) = current_unit_id(state) else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return;
            };
            STORE::set(ExecutePayload::new(ExecuteAction::EditOverride, unit));
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        CystAction::CopyUnitPath => {
            let Some(unit) = current_unit_id(state) else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return;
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
        }
        CystAction::CopyUnitName => {
            let Some(unit) = current_unit_id(state) else {
                TOAST::notice(ToastStyle::Warning, "No unit selected");
                return;
            };
            clipboard::copy_text(unit.name, true);
        }
        CystAction::PageHelp => {
            STORE::set(ExecutePayload::new(
                ExecuteAction::PageHelp,
                UnitId::default(),
            ));
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        CystAction::Refresh => {
            spawn_fetch(VIEW::scope(), ctx.patterns.clone());
            previewer.refresh(state);
            footer::on_cursor_change(state, ctx.fetch_runtime);
            TOAST::persist("Refresh", "Refreshing units…");
        }
        CystAction::RefreshSilent => {
            spawn_fetch(VIEW::scope(), ctx.patterns.clone());
            footer::on_cursor_change(state, ctx.fetch_runtime);
        }
        CystAction::DismissToast => {
            TOAST::dismiss();
        }
        CystAction::ToggleToastWrap => {
            state.ui.toast.wrap(!state.ui.toast.is_wrap());
        }
        CystAction::EnableToastRefresh => {
            VIEW::set_toast_auto_refresh(true);
            footer::on_cursor_change(state, ctx.fetch_runtime);
            status::update_status(state);
        }
        CystAction::ActionMenu
        | CystAction::FilterMenu
        | CystAction::PreviewMenu
        | CystAction::Confirm
        | CystAction::Prompt
        | CystAction::AcceptBackward => {}
        CystAction::DaemonReload => {
            mutations::start_daemon_reload();
        }
        CystAction::JumpRelated => {
            jump_related(state);
        }
        CystAction::AuthFallback(argv) => {
            STORE::set(ExecutePayload::auth_fallback(argv));
            state.set_interrupt(Interrupt::Execute, String::new());
        }
        CystAction::RemoteEscalation(argv) => {
            let host = GLOBAL::backend()
                .remote_host()
                .unwrap_or("remote host")
                .to_string();
            let commands: Vec<String> = argv.iter().map(|argv| argv.join(" ")).collect();
            let prompt = ConfirmPrompt::new(
                "Remote escalation",
                format!("Run on {host} with elevated privileges?"),
                commands,
            )
            .on_confirm(move || {
                GLOBAL::send_action(CystAction::AuthFallback(argv.clone()));
            });
            STORE::set(prompt);
            GLOBAL::send_action(MMAction::Overlay(OverlayId::Confirm.index()));
        }
        CystAction::StartUnit
        | CystAction::StopUnit
        | CystAction::RestartUnit
        | CystAction::ReloadUnit
        | CystAction::EnableUnit
        | CystAction::DisableUnit
        | CystAction::MaskUnit
        | CystAction::UnmaskUnit
        | CystAction::ResetFailedUnit
        | CystAction::KillUnit => {
            let targets = state.map_selected_to_vec(|_, item| item.id.clone());
            let op = match action {
                CystAction::StartUnit => UnitOp::Start,
                CystAction::StopUnit => UnitOp::Stop,
                CystAction::RestartUnit => UnitOp::Restart {
                    force_reload: false,
                },
                CystAction::ReloadUnit => UnitOp::Reload,
                CystAction::EnableUnit => UnitOp::Enable {
                    now: false,
                    runtime: false,
                },
                CystAction::DisableUnit => UnitOp::Disable {
                    now: false,
                    runtime: false,
                },
                CystAction::MaskUnit => UnitOp::Mask {
                    now: false,
                    runtime: false,
                },
                CystAction::UnmaskUnit => UnitOp::Unmask {
                    now: false,
                    runtime: false,
                },
                CystAction::ResetFailedUnit => UnitOp::ResetFailed,
                CystAction::KillUnit => UnitOp::Kill {
                    signal: "SIGTERM".to_string(),
                },
                _ => unreachable!(),
            };
            overlays::action_menu::confirm_and_run(op, targets, state);
        }
        CystAction::Noop => {}
    }
}

fn apply_pending_cursor_jump(state: &mut MMState<'_, UnitItem, ()>) {
    let Some(PendingCursorJump(id)) = STORE::take::<PendingCursorJump>() else {
        return;
    };
    let items = UNITS::filtered_sorted_items();
    if let Some(pos) = items.iter().position(|item| item.id == id) {
        state.picker_ui.results.cursor_jump(pos as u32);
    }
}

fn jump_related(state: &mut MMState<'_, UnitItem, ()>) {
    let Some(id) = current_unit_id(state) else {
        TOAST::notice(ToastStyle::Warning, "No unit selected");
        return;
    };
    let Some(record) = UNITS::get(&id) else {
        TOAST::notice(ToastStyle::Warning, "Selected unit is no longer available");
        return;
    };
    let related_name = record.runtime.as_ref().and_then(|runtime| {
        runtime
            .triggered_unit
            .clone()
            .or_else(|| runtime.triggers.first().cloned())
            .or_else(|| runtime.triggered_by.first().cloned())
    });
    let Some(related_name) = related_name else {
        TOAST::notice(
            ToastStyle::Warning,
            format!("No related unit known for {}", id.name),
        );
        return;
    };
    let related = UnitId::new(related_name.clone(), id.scope);
    let Some(related_record) = UNITS::get(&related) else {
        TOAST::notice(
            ToastStyle::Warning,
            format!("Related unit {related_name} is not in the unit list"),
        );
        return;
    };

    if !VIEW::scope().includes(related.scope) {
        VIEW::set_scope(ScopeFilter::All);
    }
    VIEW::with_filter_mut(|filter| {
        filter.visible_types.insert(related_record.kind);
        if related_record.is_template {
            filter.show_templates = true;
        }
        let not_found =
            related_record.load_state == "not-found" || related_record.active_state == "not-found";
        if not_found {
            filter.show_not_found = true;
            filter.load.insert(LoadFilter::NotFound);
        }
        if filter.failed_only && !related_record.is_failed_or_pending() {
            filter.failed_only = false;
        }
        if !filter.activation.is_empty()
            && !filter
                .activation
                .iter()
                .any(|state| state.matches(&related_record))
        {
            filter.activation.clear();
        }
        if !filter.enablement.is_empty()
            && !filter
                .enablement
                .iter()
                .any(|state| state.matches(&related_record))
        {
            filter.enablement.clear();
        }
        if !filter.load.is_empty()
            && !filter
                .load
                .iter()
                .any(|state| state.matches(&related_record))
        {
            filter.load.insert(LoadFilter::Loaded);
        }
        if !filter.origin.is_empty()
            && !filter
                .origin
                .iter()
                .any(|state| state.matches(&related_record))
        {
            filter.origin.clear();
        }
    });
    if !state.picker_ui.query.input().trim().is_empty() {
        state.picker_ui.query.clear();
        state.insert(Event::QueryChange);
    }
    STORE::set(PendingCursorJump(related));
    columns::requery(state);
    status::update_status(state);
}
