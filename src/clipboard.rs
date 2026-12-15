//! Process-wide text clipboard backed by OSC 52 or an external clipboard tool.
//!
//! [`init`] records the terminal config once at TUI startup. Async copies are
//! serialized by a write lock and a monotonic sequence counter so an older
//! copy that was still waiting for the clipboard server cannot overwrite a
//! newer one. The pager copies synchronously from its own thread.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cba::broc::CommandExt;
use matchmaker::message::RenderCommand;
use ratatui::text::Span;

use crate::{
    tui::state::{GLOBAL, TOAST, ToastStyle},
    utils::osc52,
};

/// Clipboard settings consulted by every copy.
pub struct ClipboardSettings {
    /// Whether text copies go to the terminal via OSC 52 instead of a local
    /// clipboard command.
    pub use_osc52: bool,
    /// Whether copied text keeps its trailing newline
    /// (`tui.copy_trailing_newline`).
    pub copy_trailing_newline: bool,
}

pub static CLIPBOARD: Mutex<Option<ClipboardSettings>> = Mutex::new(None);
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Record the terminal clipboard settings.
pub fn init(use_osc52: bool, copy_trailing_newline: bool) {
    *lock() = Some(ClipboardSettings {
        use_osc52,
        copy_trailing_newline,
    });
}

fn perform_copy(text: String, toast: bool, seq: u64) {
    let span = text_summary(&text);
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq < SEQ.load(Ordering::Relaxed) {
        return;
    }
    report(write(text), vec![span], toast);
}

/// Copy a complete text payload through the active backend. `toast` reports
/// the outcome in the toast log.
pub fn copy_text(text: String, toast: bool) {
    if text.is_empty() {
        return;
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(move || perform_copy(text, toast, seq));
    } else {
        perform_copy(text, toast, seq);
    }
}

/// Copy synchronously; used by CLI paths that exit right after the copy.
pub fn copy_text_sync(text: String, toast: bool) {
    if text.is_empty() {
        return;
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    perform_copy(text, toast, seq);
}

/// Copy text from the pager through the active backend. The pager runs on its
/// own thread (outside the task pool), so the write happens synchronously and
/// failures are logged, not toasted.
pub fn copy_from_pager(text: String) {
    if text.is_empty() {
        return;
    }
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = write(text) {
        log::error!("Pager clipboard copy failed: {e}");
    }
}

/// Which clipboard a completed copy reached.
enum Written {
    /// A local clipboard command (or `$CLIPcmd`).
    Local,
    /// The terminal, via OSC 52: the UI stream was bypassed.
    Osc52,
}

/// Write one text payload through the active backend, applying the
/// trailing-newline policy.
fn write(mut text: String) -> Result<Written, String> {
    let guard = lock();
    let Some(settings) = guard.as_ref() else {
        apply_newline_policy(&mut text, false);
        if let Some(cmd) = clip_cmd() {
            return write_to_command(&cmd, &text)
                .map(|()| Written::Local)
                .map_err(|e| e.to_string());
        }
        return osc52::write_osc52(&text)
            .map(|()| Written::Osc52)
            .map_err(|e| e.to_string());
    };
    apply_newline_policy(&mut text, settings.copy_trailing_newline);
    if settings.use_osc52 {
        return osc52::write_osc52(&text)
            .map(|()| Written::Osc52)
            .map_err(|e| e.to_string());
    }
    let Some(cmd) = clip_cmd() else {
        return Err(
            "no clipboard command available (set $CLIPcmd or install wl-copy/xclip/xsel)".into(),
        );
    };
    write_to_command(&cmd, &text)
        .map(|()| Written::Local)
        .map_err(|e| e.to_string())
}

/// `$CLIPcmd` when set, otherwise the first available platform clipboard tool.
fn clip_cmd() -> Option<String> {
    if let Ok(cmd) = std::env::var("CLIPcmd")
        && !cmd.trim().is_empty()
    {
        return Some(cmd);
    }
    guess_clip_cmd()
}

fn guess_clip_cmd() -> Option<String> {
    #[cfg(target_os = "macos")]
    if cba::broc::has("pbcopy") {
        return Some("pbcopy".to_string());
    }

    #[cfg(target_os = "linux")]
    {
        if cba::broc::has("wl-copy") {
            return Some("wl-copy".to_string());
        }
        if cba::broc::has("xclip") {
            return Some("xclip -selection clipboard -in".to_string());
        }
        if cba::broc::has("xsel") {
            return Some("xsel --clipboard --input".to_string());
        }
    }

    #[cfg(target_os = "windows")]
    {
        return Some("clip".to_string());
    }

    None
}

fn write_to_command(cmd: &str, text: &str) -> std::io::Result<()> {
    let mut child = Command::from_script(cmd, &[])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
        stdin.flush()?;
    }
    wait_with_timeout(child, Duration::from_millis(500));
    Ok(())
}

/// Wait briefly for a clipboard helper to exit; a helper that lingers (e.g.
/// `wl-copy` serving the selection) is left running in the background.
fn wait_with_timeout(mut child: std::process::Child, timeout: Duration) {
    let start = Instant::now();
    let handle = std::thread::spawn(move || {
        let _ = child.wait();
    });
    while start.elapsed() < timeout {
        if handle.is_finished() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    log::warn!("clipboard helper did not exit within {timeout:?}");
}

/// Report a finished copy: the success or error toast when the caller asked
/// for one — a silent copy just logs the failure — and the repaint an OSC 52
/// write needs.
fn report(result: Result<Written, String>, spans: Vec<Span<'static>>, toast: bool) {
    match result {
        Ok(written) => {
            if toast {
                TOAST::SUSTAINED.push(ToastStyle::Success, "Copied", spans);
            }
            if matches!(written, Written::Osc52) {
                // the sequence bypassed the TUI stream: repaint
                GLOBAL::send_mm(RenderCommand::Redraw);
            }
        }
        Err(e) => {
            log::error!("Clipboard write failed: {e}");
            if toast {
                TOAST::push(ToastStyle::Error, "Failed to copy", spans);
            }
        }
    }
}

fn lock() -> MutexGuard<'static, Option<ClipboardSettings>> {
    CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// One-line, length-capped representation of copied text for toast display.
fn text_summary(text: &str) -> Span<'static> {
    const MAX_CHARS: usize = 32;
    let first = text.lines().next().unwrap_or_default();
    let mut s: String = first.chars().take(MAX_CHARS).collect();
    if first.chars().count() > MAX_CHARS {
        s.push('…');
    }
    Span::from(s)
}

fn apply_newline_policy(text: &mut String, copy_trailing_newline: bool) {
    if !copy_trailing_newline && text.ends_with('\n') {
        text.pop();

        if text.ends_with('\r') {
            text.pop();
        }
    }
}
