//! Lean pager: uncolored minus for command output and plain-text fallback.
//!
//! [`page_child`] pages a spawned command's stdout, [`page_child_streaming`]
//! starts the pager immediately for follow-mode streams even before the first
//! line arrives, [`page_text`] and [`page_reader`] page a string or stream.
//! `force_tty` (execute paths) draws on `/dev/tty`; otherwise stdout is probed
//! — a terminal runs interactive minus on it, a pipe or file is streamed
//! straight through without paging. Finite output never starts a pager when
//! it is empty.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Cursor, IsTerminal, Read, Write},
    path::Path,
    process::Child,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use cba::broc::{ChildExt, TTY_HANDLE};
use log::error;
use minus::{LineNumbers, Pager, hooks::Hook, input::InputEvent};

use crate::{config::PagerConfig, tui::state::GLOBAL};

/// Prompt shown when `prompt` is unset.
const DEFAULT_PROMPT: &str = "alt-h for help, q to quit";

/// Hint shown while text is selected, when copying needs `y`.
const SELECTION_HINT: &str = "y to copy, Esc to clear";

fn pager_cfg() -> &'static PagerConfig {
    static DEFAULT: OnceLock<PagerConfig> = OnceLock::new();
    GLOBAL::try_cfg()
        .map(|cfg| &cfg.pager)
        .unwrap_or_else(|| DEFAULT.get_or_init(PagerConfig::default))
}

/// Apply the pager config: line numbers, follow mode, line wrap, smart-case
/// search, the footer prompt, and the copy binding.
fn configure_pager(pager: &Pager, stream_follow: bool) {
    let cfg = pager_cfg();

    let _ = pager.set_line_numbers(if cfg.line_numbers {
        LineNumbers::Enabled
    } else {
        LineNumbers::Disabled
    });
    if cfg.follow || stream_follow {
        let _ = pager.follow_output(true);
    }
    if !cfg.wrap {
        let _ = pager.horizontal_scroll(true);
    }
    let _ = pager.set_prompt(DEFAULT_PROMPT);
    let _ = pager.set_smart_case(cfg.smart_case);

    // Default bindings plus Alt-h help, Alt-w wrap toggle, horizontal mouse
    // scroll, and copy-to-clipboard.
    let mut input_register = minus::input::HashedEventRegister::default();
    input_register.add_help_key(&[]);
    input_register.add_described_key_events(&["m-w"], "toggle line wrap", |_, ps| {
        InputEvent::HorizontalScroll(!ps.screen.line_wrapping())
    });
    if cfg.mouse_horizontal_scroll {
        input_register.add_horizontal_mouse_scroll();
    }
    let toast_pager = pager.clone();
    if cfg.copy_on_select {
        input_register.add_mouse_events(&["left:up"], move |_, ps| {
            if ps.selection.is_some()
                && ps.selection != ps.selection_anchor
                && let Some(text) = ps.extract_selection()
            {
                crate::clipboard::copy_from_pager(text);
                let _ = toast_pager.send_toast("Copied!");
            }
            InputEvent::ClearSelection
        });
    } else {
        input_register.add_copy_key(&["y"], move |text| {
            crate::clipboard::copy_from_pager(text.to_string());
            let _ = toast_pager.send_toast("Copied!");
        });
        let _ = pager.set_selection_hint(SELECTION_HINT);
    }
    let _ = pager.set_input_classifier(Box::new(input_register));
}

/// Shared handle to a paged child. The pager exit hook kills a still-running
/// child; `killed_early` records that the kill succeeded so the caller can
/// treat a user-requested pager quit as a normal exit rather than an error.
#[derive(Clone)]
struct ChildHandle {
    slot: Arc<Mutex<Option<Child>>>,
    killed_early: Arc<AtomicBool>,
}

/// Neutralize minus's pre-populated `PostPagerExit` id-1 hook (`process::exit`)
/// and, when paging a child process, install id-2 to kill it when the pager is
/// quit early. The hook only kills; [`page_child`] reaps the child afterwards,
/// which a take-and-reap in the hook would prevent.
fn configure_hooks(pager: &Pager, child: Option<&ChildHandle>) {
    let _ = pager.remove_hook(Hook::PostPagerExit, 1);
    let _ = pager.add_hook(Hook::PostPagerExit, 1, Box::new(|_| {}));
    if let Some(child) = child {
        let child_hook = child.clone();
        let _ = pager.add_hook(
            Hook::PostPagerExit,
            2,
            Box::new(move |_| {
                if kill_child(&child_hook.slot) {
                    child_hook.killed_early.store(true, Ordering::SeqCst);
                }
            }),
        );
    }
}

/// Kill a still-running child without reaping it, leaving the [`Child`] in
/// place so the caller can wait on it and read its exit status.
fn kill_child(slot: &Mutex<Option<Child>>) -> bool {
    if let Some(child) = slot.lock().unwrap().as_mut() {
        return child.kill().is_ok();
    }
    false
}

/// Grace period before killing a paged child that kept running after stdout closed.
const CHILD_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Page a spawned child's stdout, or wait for a child that has none. Returns
/// once the child has been reaped; quitting the pager early kills it through
/// the `PostPagerExit` hook, and a child that lingers past stdout EOF is
/// killed after [`CHILD_WAIT_TIMEOUT`].
pub fn page_child(mut child: Child) -> io::Result<bool> {
    let Some(stdout) = child.stdout.take() else {
        return Ok(child.wait()?.success());
    };
    let handle = ChildHandle {
        slot: Arc::new(Mutex::new(Some(child))),
        killed_early: Arc::new(AtomicBool::new(false)),
    };
    let paged = page_into(stdout, true, Some(handle.clone()), true);
    finish_paged_child(handle, paged)
}

/// Page a child whose output may stay empty for an arbitrary time (for
/// example `journalctl --follow`). Unlike [`page_child`], the pager
/// is attached immediately without peeking for a first line, so a follow
/// stream with no history opens instantly and `q` can exit it.
pub fn page_child_streaming(mut child: Child) -> io::Result<bool> {
    let Some(stdout) = child.stdout.take() else {
        return Ok(child.wait()?.success());
    };
    let handle = ChildHandle {
        slot: Arc::new(Mutex::new(Some(child))),
        killed_early: Arc::new(AtomicBool::new(false)),
    };
    let paged = page_into(stdout, true, Some(handle.clone()), false);
    finish_paged_child(handle, paged)
}

fn finish_paged_child(handle: ChildHandle, paged: io::Result<bool>) -> io::Result<bool> {
    // The hook killed the child when the pager exited early; otherwise wait
    // briefly for it to exit as its stdout pipe closed, then reap it.
    let mut child = handle
        .slot
        .lock()
        .unwrap()
        .take()
        .expect("child remains in slot until reaped");
    let killed_early = handle.killed_early.load(Ordering::SeqCst);
    let status_ok = match child.wait_with_timeout(CHILD_WAIT_TIMEOUT) {
        Ok(status) => killed_early || status.success(),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => false,
        Err(e) => return Err(e),
    };
    paged.map(|shown| shown && status_ok)
}

/// Page any reader. `force_tty` draws on `/dev/tty` (the caller owns stdout);
/// with `force_tty = false` a non-terminal stdout is streamed through unpaged.
pub fn page_reader<R: Read>(r: R, force_tty: bool) -> io::Result<()> {
    page_into(r, force_tty, None, true).map(|_| ())
}

/// Page a complete text payload.
pub fn page_text(text: &str, force_tty: bool) -> io::Result<()> {
    page_reader(Cursor::new(text.as_bytes().to_vec()), force_tty)
}

/// Page a file. With `force_tty` the output sink is `/dev/tty`.
pub fn page_file(path: &Path, force_tty: bool) -> io::Result<()> {
    let file =
        File::open(path).inspect_err(|e| error!("pager: cannot open {}: {e}", path.display()))?;
    page_reader(file, force_tty)
}

/// Shared implementation of [`page_child`], [`page_child_streaming`], and
/// [`page_reader`]. Returns `false` when `force_tty` could not attach to
/// `/dev/tty`.
fn page_into<R: Read>(
    source: R,
    force_tty: bool,
    child: Option<ChildHandle>,
    peek_empty: bool,
) -> io::Result<bool> {
    if peek_empty {
        // Never start a pager on empty finite output: probe the first line and
        // hand it back to the feed.
        let mut feed = BufReader::new(source);
        let mut first_line = Vec::new();
        if feed.read_until(b'\n', &mut first_line)? == 0 {
            return Ok(true);
        }
        let feed = Cursor::new(first_line).chain(feed);
        if force_tty || io::stdout().is_terminal() {
            page_tty(feed, force_tty, child, false)
        } else {
            stream_unpaged(feed)
        }
    } else {
        let feed = BufReader::new(source);
        if force_tty || io::stdout().is_terminal() {
            page_tty(feed, force_tty, child, true)
        } else {
            stream_unpaged(feed)
        }
    }
}

fn stream_unpaged(mut feed: impl Read) -> io::Result<bool> {
    // stdout is not a terminal: no paging — stream straight through.
    let mut stdout = io::stdout().lock();
    io::copy(&mut feed, &mut stdout)?;
    stdout.flush()?;
    Ok(true)
}

/// Interactive minus. With `force_tty` the output sink is `/dev/tty`;
/// otherwise minus keeps its default stdout sink, which the caller verified is
/// a terminal. Streams feed incrementally. Returns `false` when `force_tty`
/// could not attach to `/dev/tty`.
fn page_tty(
    mut source: impl Read,
    force_tty: bool,
    child: Option<ChildHandle>,
    stream_follow: bool,
) -> io::Result<bool> {
    let pager = Pager::new();
    configure_pager(&pager, stream_follow);
    if force_tty {
        let tty = TTY_HANDLE.as_ref().and_then(|tty| tty.try_clone().ok());
        let Some(tty) = tty else {
            // No /dev/tty: don't run minus; drop the output.
            error!("pager: /dev/tty is unavailable; dropping output");
            io::copy(&mut source, &mut io::sink())?;
            return Ok(false);
        };
        if let Err(e) = pager.set_output_sink(tty) {
            error!("pager: failed setting minus output sink: {e}");
            io::copy(&mut source, &mut io::sink())?;
            return Ok(false);
        }
    }
    configure_hooks(&pager, child.as_ref());

    let pager_for_thread = pager.clone();
    let pager_thread = thread::spawn(move || {
        let _ = minus::dynamic_paging(pager_for_thread);
    });

    let mut feed = BufReader::new(source);
    let mut line = Vec::new();
    loop {
        line.clear();
        match feed.read_until(b'\n', &mut line) {
            Ok(0) => break, // EOF: the command finished (or was killed)
            Ok(_) => {
                let text = String::from_utf8_lossy(&line).into_owned();
                if pager.push_str(text).is_err() {
                    break; // pager quit; stop feeding
                }
            }
            Err(e) => {
                error!("pager: failed reading output: {e}");
                break;
            }
        }
    }
    drop(feed);
    let _ = pager.end_data();
    let _ = pager_thread.join();
    Ok(true)
}
