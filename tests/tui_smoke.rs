use std::time::Duration;

use cyst::{
    backend::model::{UnitId, UnitKind, UnitOrigin, UnitRecord, UnitScope},
    cli::{Fullscreen, GlobalOpts},
    config::{AppConfig, FooterMode, MMConfig},
    tui::{TuiHooks, run_with},
};
use matchmaker::{
    action::Action as MMAction, config::TerminalConfig, message::RenderCommand, tui::IoStream,
};

static TUI_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&d) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn opts() -> GlobalOpts {
    GlobalOpts {
        user: false,
        system: false,
        host: None,
        remote: false,
        types: Vec::new(),
        state: Vec::new(),
        fullscreen: Fullscreen::Auto,
        json: false,
        quiet: 0,
        verbose: 0,
    }
}

#[tokio::test]
async fn tui_smoke_renders_units_footer_and_exits_cleanly() {
    let _guard = TUI_LOCK.lock().await;
    matchmaker::test::clear();

    let record = UnitRecord {
        id: UnitId::new("smoke.service", UnitScope::System),
        kind: UnitKind::Service,
        stem: "smoke".to_string(),
        is_template: false,
        description: "Smoke test service".to_string(),
        load_state: "loaded".to_string(),
        active_state: "active".to_string(),
        sub_state: "running".to_string(),
        enablement_state: Some("enabled".to_string()),
        file_path: Some("/usr/lib/systemd/system/smoke.service".to_string()),
        need_daemon_reload: false,
        origin: UnitOrigin::Vendor,
        runtime: None,
    };

    let record_two = UnitRecord {
        id: UnitId::new("second.service", UnitScope::System),
        kind: UnitKind::Service,
        stem: "second".to_string(),
        is_template: false,
        description: "Second test service".to_string(),
        load_state: "loaded".to_string(),
        active_state: "inactive".to_string(),
        sub_state: "dead".to_string(),
        enablement_state: Some("disabled".to_string()),
        file_path: Some("/usr/lib/systemd/system/second.service".to_string()),
        need_daemon_reload: false,
        origin: UnitOrigin::Vendor,
        runtime: None,
    };

    let mut cfg = AppConfig::default();
    cfg.ui.footer_mode = FooterMode::Full;
    let mm_cfg = MMConfig::default();

    #[derive(Default)]
    struct SmokeSeen {
        initial: std::sync::atomic::AtomicBool,
        preview: std::sync::atomic::AtomicBool,
        moved: std::sync::atomic::AtomicBool,
        dismissed: std::sync::atomic::AtomicBool,
    }
    let seen = std::sync::Arc::new(SmokeSeen::default());

    let hooks = TuiHooks {
        tui: Some(TerminalConfig {
            stream: IoStream::Test,
            ..Default::default()
        }),
        event_loop_optional: true,
        initial_units: vec![record, record_two],
        fetch: false,
        fetch_runtime: false,
        on_start: Some({
            let seen = seen.clone();
            Box::new(move |tx| {
                let seen = seen.clone();
                tokio::spawn(async move {
                    async fn wait_until<F>(from: usize, mut pred: F) -> Option<usize>
                    where
                        F: FnMut(&str) -> bool,
                    {
                        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
                        while tokio::time::Instant::now() < deadline {
                            let raw = matchmaker::test::contents();
                            let slice = raw.get(from..).unwrap_or("");
                            let plain = strip_ansi(slice);
                            if pred(&plain) {
                                return Some(raw.len());
                            }
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                        None
                    }

                    if let Some(m1) = wait_until(0, |b| {
                        b.contains("second.service")
                            && b.contains("disabled")
                            && b.contains("File:")
                    })
                    .await
                    {
                        seen.initial
                            .store(true, std::sync::atomic::Ordering::Relaxed);

                        let _ = tx.send(RenderCommand::Action(MMAction::Custom(
                            cyst::tui::action::CystAction::SetPreviewMode(
                                cyst::tui::state::view::PreviewMode::Deps,
                            ),
                        )));
                        if let Some(m2) = wait_until(m1, |b| b.contains("preview: deps")).await {
                            seen.preview
                                .store(true, std::sync::atomic::Ordering::Relaxed);

                            let _ = tx.send(RenderCommand::Action(MMAction::Up(1)));
                            if let Some(m3) = wait_until(m2, |b| {
                                b.contains("smoke.service")
                                    && b.contains("File:")
                                    && !b.contains("preview: deps")
                            })
                            .await
                            {
                                seen.moved.store(true, std::sync::atomic::Ordering::Relaxed);

                                let _ = tx.send(RenderCommand::Action(MMAction::Custom(
                                    cyst::tui::action::CystAction::DismissToast,
                                )));
                                if wait_until(m3, |b| !b.is_empty() && !b.contains("File:"))
                                    .await
                                    .is_some()
                                {
                                    seen.dismissed
                                        .store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                        }
                    }

                    let _ = tx.send(RenderCommand::Action(MMAction::Quit(0)));
                });
            })
        }),
    };

    let code = run_with(opts(), cfg, mm_cfg, hooks)
        .await
        .expect("headless TUI run should not error");
    assert_eq!(code, 0);

    let plain = strip_ansi(&matchmaker::test::contents());
    assert!(
        seen.initial.load(std::sync::atomic::Ordering::Relaxed),
        "initial unit info never rendered: {plain}"
    );
    assert!(
        seen.preview.load(std::sync::atomic::Ordering::Relaxed),
        "preview toast never appeared: {plain}"
    );
    assert!(
        seen.moved.load(std::sync::atomic::Ordering::Relaxed),
        "Up did not clear preview toast and restore unit info: {plain}"
    );
    assert!(
        seen.dismissed.load(std::sync::atomic::Ordering::Relaxed),
        "DismissToast did not trigger toast clear frame: {plain}"
    );
}
