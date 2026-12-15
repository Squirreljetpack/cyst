//! Toast state backed by matchmaker's process-wide toast log.
//!
//! Toasts carry a [`ToastFlags`] discriminant that controls clearing:
//! - `TRANSIENT` disappears on the first cursor move.
//! - `SUSTAINED` survives programmatic refresh but clears on user cursor move.
//! - `PERSIST` stays until explicitly retired by prefix.

use std::borrow::Cow;
use std::fmt;

use bitflags::bitflags;
use matchmaker::{
    action::Action,
    message::RenderCommand,
    ui::toast::{self, ToastEntry},
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::tui::{action::CystAction, state::GLOBAL};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastStyle {
    #[default]
    Normal,
    Info,
    Success,
    Warning,
    Error,
}

impl ToastStyle {
    pub fn style(self) -> Style {
        let toast = &crate::tui::styles().toast;
        match self {
            Self::Normal => toast.normal.into(),
            Self::Info => toast.info.into(),
            Self::Success => toast.success.into(),
            Self::Warning => toast.warning.into(),
            Self::Error => toast.error.into(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Note",
            Self::Info => "Info",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Error => "Error",
        }
    }
}

impl fmt::Display for ToastStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ToastFlags: u8 {
        const TRANSIENT = 1 << 0;
        const SUSTAINED = 1 << 1;
        const PERSIST = 1 << 2;
        const INFO = 1 << 3;
    }
}

fn wake_ui() {
    GLOBAL::send_mm(RenderCommand::Tick);
}

fn is_status_entry(entry: &ToastEntry) -> bool {
    !entry.prefix.content.is_empty()
}

fn keep_for_cursor_move(entry: &ToastEntry, keep_info: bool) -> bool {
    let keep_mask = if keep_info {
        ToastFlags::PERSIST | ToastFlags::INFO
    } else {
        ToastFlags::PERSIST
    };
    entry.discriminant & keep_mask.bits() != 0
}

impl ToastFlags {
    /// Push items under a styled prefix, merging deduplicated items into the
    /// latest matching entry.
    pub fn push(
        self,
        style: ToastStyle,
        prefix: impl Into<Cow<'static, str>>,
        items: impl IntoIterator<Item = Span<'static>>,
    ) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        for item in items {
            let line = Line::from(item);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        if lines.is_empty() {
            return;
        }

        let prefix = prefix.into();
        let discriminant = self.bits();
        let style = style.style();

        let changed = toast::with_log(|entries| {
            // Any prefixed status message clears out the unprefixed unit info lines.
            entries.retain(is_status_entry);
            let found = entries.iter_mut().rev().find(|entry| {
                entry.discriminant == discriminant
                    && entry.prefix.content == prefix
                    && entry.prefix.style == style
            });
            match found {
                Some(entry) => {
                    let mut changed = false;
                    for line in lines {
                        if !entry.message.contains(&line) {
                            entry.message.push(line);
                            changed = true;
                        }
                    }
                    changed
                }
                None => {
                    entries.push(ToastEntry {
                        prefix: Span::styled(prefix, style),
                        message: lines,
                        discriminant,
                    });
                    true
                }
            }
        });

        if changed {
            wake_ui();
        }
    }

    /// Push items under a styled prefix, replacing any existing entry with the
    /// same prefix instead of appending comma-separated duplicates.
    pub fn replace(
        self,
        style: ToastStyle,
        prefix: impl Into<Cow<'static, str>>,
        msg: impl Into<Cow<'static, str>>,
    ) {
        let prefix = prefix.into();
        let msg = msg.into();
        let discriminant = self.bits();
        let prefix_style = style.style();
        toast::with_log(|entries| {
            entries.retain(|entry| {
                is_status_entry(entry)
                    && !(entry.discriminant == discriminant && entry.prefix.content == prefix)
            });
            entries.push(ToastEntry {
                prefix: Span::styled(prefix, prefix_style),
                message: vec![Line::from(Span::raw(msg))],
                discriminant,
            });
        });
        wake_ui();
    }

    /// Push a single notice line prefixed by the style's label.
    pub fn notice(self, style: ToastStyle, msg: impl Into<Cow<'static, str>>) {
        let msg = msg.into();
        self.push(style, style.label(), [Span::styled(msg, style.style())]);
    }

    /// Like [`Self::notice`], replacing an existing entry with the same prefix
    /// in place instead of appending a duplicate line.
    pub fn replace_notice(self, style: ToastStyle, msg: impl Into<Cow<'static, str>>) {
        let msg = msg.into();
        let prefix = style.label();
        let discriminant = self.bits();
        let style = style.style();
        toast::with_log(|entries| {
            entries.retain(|entry| {
                is_status_entry(entry)
                    && !(entry.discriminant == discriminant && entry.prefix.content == prefix)
            });
            entries.push(ToastEntry {
                prefix: Span::styled(prefix, style),
                message: vec![Line::from(Span::styled(msg, style))],
                discriminant,
            });
        });
        wake_ui();
    }

    /// Retire every entry matching `prefix` in this scope.
    pub fn retire(self, prefix: &str) {
        let discriminant = self.bits();
        if toast::retain(|entry| {
            !(entry.discriminant == discriminant && entry.prefix.content == prefix)
        }) {
            wake_ui();
        }
    }

    /// Retain only entries belonging to this flag set.
    pub fn clear_other(self) {
        let discriminant = self.bits();
        if toast::retain(|entry| entry.discriminant == discriminant) {
            wake_ui();
        }
    }
}

pub struct TOAST;

impl TOAST {
    pub const TRANSIENT: ToastFlags = ToastFlags::TRANSIENT;
    pub const SUSTAINED: ToastFlags = ToastFlags::SUSTAINED;
    pub const PERSIST: ToastFlags = ToastFlags::PERSIST;

    /// Push transient items under a styled prefix.
    pub fn push(
        style: ToastStyle,
        prefix: impl Into<Cow<'static, str>>,
        items: impl IntoIterator<Item = Span<'static>>,
    ) {
        ToastFlags::TRANSIENT.push(style, prefix, items);
    }

    /// Push a transient notice line prefixed by the style's label.
    pub fn notice(style: ToastStyle, msg: impl Into<Cow<'static, str>>) {
        ToastFlags::TRANSIENT.notice(style, msg);
    }

    /// Replace a transient status entry using a custom semantic prefix.
    pub fn replace(
        style: ToastStyle,
        prefix: impl Into<Cow<'static, str>>,
        msg: impl Into<Cow<'static, str>>,
    ) {
        ToastFlags::TRANSIENT.replace(style, prefix, msg);
    }

    /// Push/replace a persistent in-flight operation toast.
    pub fn persist(prefix: impl Into<Cow<'static, str>>, msg: impl Into<Cow<'static, str>>) {
        let prefix = prefix.into();
        let msg = msg.into();
        let prefix = prefix.as_ref().to_string();
        let style = ToastStyle::Info.style();
        toast::with_log(|entries| {
            entries.retain(|entry| {
                is_status_entry(entry)
                    && !(entry.discriminant == ToastFlags::PERSIST.bits()
                        && entry.prefix.content == prefix)
            });
            entries.push(ToastEntry {
                prefix: Span::styled(prefix, style),
                message: vec![Line::from(Span::raw(msg))],
                discriminant: ToastFlags::PERSIST.bits(),
            });
        });
        wake_ui();
    }

    /// Retire a persistent toast by its prefix.
    pub fn retire(prefix: &str) {
        if toast::retain(|entry| entry.prefix.content != prefix) {
            wake_ui();
        }
    }

    /// Alias for [`TOAST::retire`].
    pub fn remove(prefix: &str) {
        Self::retire(prefix);
    }

    /// Show unprefixed unit info lines in the toast log unless a prefixed
    /// status message is currently displayed.
    pub fn set_info(lines: Vec<Line<'static>>) {
        let changed = toast::with_log(|entries| {
            if entries.iter().any(is_status_entry) {
                return false;
            }
            let new_entries: Vec<ToastEntry> = lines
                .into_iter()
                .map(|line| ToastEntry {
                    prefix: Span::raw(""),
                    message: vec![line],
                    discriminant: ToastFlags::INFO.bits(),
                })
                .collect();
            if *entries == new_entries {
                return false;
            }
            *entries = new_entries;
            true
        });
        if changed {
            wake_ui();
        }
    }

    /// Clear unprefixed unit info lines without disturbing active status messages.
    pub fn clear_info() {
        Self::set_info(Vec::new());
    }

    /// Dismiss every active toast without restoring unit info lines.
    pub fn dismiss() {
        let changed = toast::with_log(|entries| {
            let had = !entries.is_empty();
            entries.clear();
            had
        });
        if changed {
            wake_ui();
        }
    }

    /// Drop transient toasts, keeping sustained results, info lines, and
    /// persistent in-flight operations.
    pub fn clear() {
        if toast::retain(|entry| {
            entry.discriminant
                & (ToastFlags::PERSIST | ToastFlags::SUSTAINED | ToastFlags::INFO).bits()
                != 0
        }) {
            wake_ui();
        }
    }

    /// Clear transient and sustained toasts on explicit cursor navigation,
    /// keeping persistent toasts (and unit info when `keep_info` is set).
    pub fn clear_on_cursor_move(action: &Action<CystAction>, keep_info: bool) {
        if matches!(
            action,
            Action::Up(_)
                | Action::Down(_)
                | Action::Pos(_)
                | Action::HalfPageUp
                | Action::HalfPageDown
        ) && toast::retain(|entry| keep_for_cursor_move(entry, keep_info))
        {
            wake_ui();
        }
    }

    /// Drop every transient and sustained toast regardless of action.
    pub fn clear_sustained(keep_info: bool) {
        if toast::retain(|entry| keep_for_cursor_move(entry, keep_info)) {
            wake_ui();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn cursor_moves_clear_non_persistent_toasts() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::tui::state::GLOBAL::init_test_senders();
        TOAST::retire("PersistTest");
        TOAST::retire("Info");
        TOAST::persist("PersistTest", "working");
        TOAST::notice(ToastStyle::Info, "done");

        let entries = toast::entries();
        assert!(entries.iter().any(|e| e.prefix.content == "PersistTest"));
        assert!(entries.iter().any(|e| e.prefix.content == "Info"));

        TOAST::clear_on_cursor_move(&Action::Down(1), true);

        let entries = toast::entries();
        assert!(entries.iter().any(|e| e.prefix.content == "PersistTest"));
        assert!(!entries.iter().any(|e| e.prefix.content == "Info"));
        TOAST::retire("PersistTest");
    }

    #[test]
    fn status_messages_clear_info_and_cursor_move_allows_restore() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::tui::state::GLOBAL::init_test_senders();
        toast::clear();

        TOAST::set_info(vec![Line::from("smoke.service")]);
        assert_eq!(toast::entries().len(), 1);
        assert!(toast::entries()[0].prefix.content.is_empty());

        // Prefixed status message clears the info line and blocks info overwrites.
        TOAST::replace(ToastStyle::Info, "sort", "alpha");
        assert!(
            toast::entries()
                .iter()
                .all(|e| !e.prefix.content.is_empty())
        );
        TOAST::set_info(vec![Line::from("ignored while status active")]);
        assert!(!toast::entries().iter().any(|e| e.prefix.content.is_empty()));

        // Up/Down clears transient/sustained status messages, allowing CursorChange restore.
        TOAST::clear_on_cursor_move(&Action::Down(1), true);
        assert!(toast::entries().is_empty());
        TOAST::set_info(vec![Line::from("restored.service")]);
        assert_eq!(toast::entries().len(), 1);
        assert!(toast::entries()[0].prefix.content.is_empty());

        // When cursor-refresh is disabled, Up/Down clears the info toast too.
        TOAST::clear_on_cursor_move(&Action::Down(1), false);
        assert!(toast::entries().is_empty());

        TOAST::clear_info();
    }
}
