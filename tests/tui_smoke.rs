use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use cyst::{
    backend::model::{UnitId, UnitKind, UnitOrigin, UnitRecord, UnitScope},
    cli::{Fullscreen, GlobalOpts},
    config::{AppConfig, FooterMode, MMConfig},
    tui::{TuiHooks, run_with},
};
use matchmaker::{
    action::Action as MMAction, config::TerminalConfig, message::RenderCommand, tui::IoStream,
};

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

fn unit(
    name: &str,
    description: &str,
    active_state: &str,
    sub_state: &str,
    enablement_state: &str,
) -> UnitRecord {
    UnitRecord {
        id: UnitId::new(name.to_string(), UnitScope::System),
        kind: UnitKind::Service,
        stem: name.trim_end_matches(".service").to_string(),
        is_template: false,
        description: description.to_string(),
        load_state: "loaded".to_string(),
        active_state: active_state.to_string(),
        sub_state: sub_state.to_string(),
        enablement_state: Some(enablement_state.to_string()),
        file_path: Some(format!("/usr/lib/systemd/system/{name}")),
        need_daemon_reload: false,
        origin: UnitOrigin::Vendor,
        runtime: None,
    }
}

#[tokio::test]
async fn tui_smoke_renders_units_footer_and_exits_cleanly() {
    matchmaker::test::clear();

    let mut cfg = AppConfig::default();
    cfg.ui.footer_mode = FooterMode::Full;
    let mm_cfg = MMConfig::default();

    let rendered = Arc::new(AtomicBool::new(false));
    let hooks = TuiHooks {
        tui: Some(TerminalConfig {
            stream: IoStream::Test,
            ..Default::default()
        }),
        event_loop_optional: true,
        initial_units: vec![
            unit("smoke.service", "Smoke test service", "active", "running", "enabled"),
            unit(
                "second.service",
                "Second test service",
                "inactive",
                "dead",
                "disabled",
            ),
        ],
        fetch: false,
        fetch_runtime: false,
        on_start: Some({
            let rendered = rendered.clone();
            Box::new(move |tx| {
                let rendered = rendered.clone();
                tokio::spawn(async move {
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
                    while tokio::time::Instant::now() < deadline {
                        let plain = strip_ansi(&matchmaker::test::contents());
                        if plain.contains("smoke")
                            && plain.contains("second.service")
                            && plain.contains("File:")
                        {
                            rendered.store(true, Ordering::Relaxed);
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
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
        rendered.load(Ordering::Relaxed),
        "initial units/footer never rendered: {plain}"
    );
}
