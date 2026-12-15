//! Process-global handles and the thread-local bind sender.
//!
//! Background tasks never lock UI state: they push actions or render commands
//! through the senders stored here, and the render thread folds them into the
//! thread-local stores.

use std::cell::OnceCell;
use std::sync::{Arc, OnceLock};

use arc_swap::ArcSwap;
use matchmaker::{
    binds::ResolvedBindMap,
    event::{BindSender, RenderSender},
    message::{BindDirective, RenderCommand},
};

use crate::{
    backend::Backend,
    config::{AppConfig, MMConfig},
    tui::action::CystAction,
};

static BACKEND: OnceLock<Arc<Backend>> = OnceLock::new();
static RENDER_TX: OnceLock<RenderSender<CystAction>> = OnceLock::new();
static CONFIG: OnceLock<AppConfig> = OnceLock::new();
static MM_CONFIG: OnceLock<MMConfig> = OnceLock::new();
static BINDS_PTR: OnceLock<Arc<ArcSwap<ResolvedBindMap<CystAction>>>> = OnceLock::new();

thread_local! {
    static BIND_TX: OnceCell<BindSender<CystAction>> = const { OnceCell::new() };
}

/// Initialize all process-global handles once.
pub fn init(
    backend: Arc<Backend>,
    render_tx: RenderSender<CystAction>,
    config: AppConfig,
    mm_config: MMConfig,
    binds_ptr: Arc<ArcSwap<ResolvedBindMap<CystAction>>>,
    bind_tx: BindSender<CystAction>,
) {
    let _ = BACKEND.set(backend);
    let _ = RENDER_TX.set(render_tx);
    let _ = CONFIG.set(config);
    let _ = MM_CONFIG.set(mm_config);
    let _ = BINDS_PTR.set(binds_ptr);
    BIND_TX.with(|tx| {
        let _ = tx.set(bind_tx);
    });
}

pub fn backend() -> &'static Backend {
    BACKEND.get().expect("GLOBAL not initialized").as_ref()
}

pub fn cfg() -> &'static AppConfig {
    CONFIG.get().expect("GLOBAL not initialized")
}

pub fn try_cfg() -> Option<&'static AppConfig> {
    CONFIG.get()
}

pub fn mm_cfg() -> &'static MMConfig {
    MM_CONFIG.get().expect("GLOBAL not initialized")
}

pub fn binds_ptr() -> Arc<ArcSwap<ResolvedBindMap<CystAction>>> {
    BINDS_PTR.get().expect("GLOBAL not initialized").clone()
}

pub fn send_action(action: impl Into<matchmaker::Action<CystAction>>) {
    if let Some(tx) = RENDER_TX.get()
        && let Err(err) = tx.send(RenderCommand::Action(action.into()))
    {
        log::debug!("Failed to send render action: {err}");
    }
}

pub fn send_mm(msg: RenderCommand<CystAction>) {
    if let Some(tx) = RENDER_TX.get()
        && let Err(err) = tx.send(msg)
    {
        log::debug!("Failed to send render command: {err}");
    }
}

pub fn send_bind(msg: BindDirective<CystAction>) {
    BIND_TX.with(|cell| {
        if let Some(tx) = cell.get() {
            if let Err(err) = tx.send(msg) {
                log::debug!("Failed to send bind directive: {err}");
            }
        } else {
            log::debug!("Bind sender not initialized");
        }
    });
}

#[cfg(test)]
pub fn init_test_senders() {
    let _ = BACKEND.get_or_init(|| Arc::new(Backend::new()));
    let _ = CONFIG.get_or_init(AppConfig::default);
    let _ = MM_CONFIG.get_or_init(MMConfig::default);
    let _ = BINDS_PTR.get_or_init(|| Arc::new(ArcSwap::from_pointee(ResolvedBindMap::new())));
    if RENDER_TX.get().is_none() {
        let (render_tx, _render_rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = RENDER_TX.set(render_tx);
    }
    BIND_TX.with(|cell| {
        if cell.get().is_none() {
            let (bind_tx, _bind_rx) = tokio::sync::mpsc::unbounded_channel();
            let _ = cell.set(bind_tx);
        }
    });
}
