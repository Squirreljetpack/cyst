use std::sync::LazyLock;

use matchmaker::config::StyleSetting;
use ratatui::style::{Color, Modifier};
use serde::{Deserialize, Serialize};

pub static DEFAULT_STYLES: LazyLock<StyleConfig> = LazyLock::new(StyleConfig::default);

fn style(fg: Option<Color>, modifier: Modifier) -> StyleSetting {
    StyleSetting {
        fg,
        bg: None,
        modifier,
    }
}

fn style_bg(fg: Option<Color>, bg: Option<Color>, modifier: Modifier) -> StyleSetting {
    StyleSetting { fg, bg, modifier }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnitStateStyles {
    pub active: StyleSetting,
    pub active_exited: StyleSetting,
    pub activating: StyleSetting,
    pub deactivating: StyleSetting,
    pub reloading: StyleSetting,
    pub failed: StyleSetting,
    pub inactive_enabled: StyleSetting,
    pub inactive_disabled: StyleSetting,
    pub masked: StyleSetting,
    pub not_found: StyleSetting,
    pub error: StyleSetting,
}

impl Default for UnitStateStyles {
    fn default() -> Self {
        Self {
            active: style(Some(Color::Green), Modifier::empty()),
            active_exited: style(Some(Color::Green), Modifier::DIM),
            activating: style(Some(Color::Cyan), Modifier::empty()),
            deactivating: style(Some(Color::Yellow), Modifier::empty()),
            reloading: style(Some(Color::Yellow), Modifier::empty()),
            failed: style(Some(Color::Red), Modifier::BOLD),
            inactive_enabled: style(None, Modifier::empty()),
            inactive_disabled: style(Some(Color::DarkGray), Modifier::empty()),
            masked: style(Some(Color::Magenta), Modifier::DIM),
            not_found: style(Some(Color::Yellow), Modifier::empty()),
            error: style(Some(Color::Red), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScopeStyles {
    pub system: StyleSetting,
    pub user: StyleSetting,
}

impl Default for ScopeStyles {
    fn default() -> Self {
        Self {
            system: style(Some(Color::Yellow), Modifier::empty()),
            user: style(Some(Color::Blue), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KindStyles {
    pub service: StyleSetting,
    pub timer: StyleSetting,
    pub socket: StyleSetting,
    pub path: StyleSetting,
    pub mount: StyleSetting,
    pub automount: StyleSetting,
    pub target: StyleSetting,
    pub slice: StyleSetting,
    pub scope: StyleSetting,
    pub device: StyleSetting,
    pub swap: StyleSetting,
    pub other: StyleSetting,
}

impl Default for KindStyles {
    fn default() -> Self {
        Self {
            service: style(Some(Color::Green), Modifier::DIM),
            timer: style(Some(Color::Cyan), Modifier::DIM),
            socket: style(Some(Color::Blue), Modifier::DIM),
            path: style(Some(Color::Magenta), Modifier::DIM),
            mount: style(Some(Color::Yellow), Modifier::DIM),
            automount: style(Some(Color::LightYellow), Modifier::DIM),
            target: style(Some(Color::LightBlue), Modifier::DIM),
            slice: style(Some(Color::LightMagenta), Modifier::DIM),
            scope: style(Some(Color::LightCyan), Modifier::DIM),
            device: style(Some(Color::Gray), Modifier::DIM),
            swap: style(Some(Color::LightRed), Modifier::DIM),
            other: style(Some(Color::Gray), Modifier::DIM),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IniStyles {
    pub section: StyleSetting,
    pub key: StyleSetting,
    pub value: StyleSetting,
    pub comment: StyleSetting,
    pub path: StyleSetting,
}

impl Default for IniStyles {
    fn default() -> Self {
        Self {
            section: style(Some(Color::Cyan), Modifier::BOLD),
            key: style(Some(Color::Blue), Modifier::empty()),
            value: style(Some(Color::Green), Modifier::empty()),
            comment: style(Some(Color::DarkGray), Modifier::ITALIC),
            path: style(Some(Color::Yellow), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColumnStyles {
    pub description: StyleSetting,
    pub reload_badge: StyleSetting,
    pub missing_state: StyleSetting,
}

impl Default for ColumnStyles {
    fn default() -> Self {
        Self {
            description: style(Some(Color::DarkGray), Modifier::empty()),
            reload_badge: style(Some(Color::Yellow), Modifier::empty()),
            missing_state: style(Some(Color::DarkGray), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatusStyles {
    pub scope_all: StyleSetting,
    pub scope_system: StyleSetting,
    pub scope_user: StyleSetting,
    pub failed: StyleSetting,
    pub preview: StyleSetting,
    pub toast: StyleSetting,
    pub count: StyleSetting,
    pub selection: StyleSetting,
}

impl Default for StatusStyles {
    fn default() -> Self {
        Self {
            scope_all: style(Some(Color::White), Modifier::empty()),
            scope_system: style(Some(Color::Yellow), Modifier::empty()),
            scope_user: style(Some(Color::Blue), Modifier::empty()),
            failed: style(Some(Color::Red), Modifier::empty()),
            preview: style(Some(Color::Cyan), Modifier::empty()),
            toast: style(Some(Color::Yellow), Modifier::empty()),
            count: style(Some(Color::Green), Modifier::empty()),
            selection: style(Some(Color::Yellow), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FooterStyles {
    pub label: StyleSetting,
    pub muted: StyleSetting,
    pub reload: StyleSetting,
    pub failed: StyleSetting,
}

impl Default for FooterStyles {
    fn default() -> Self {
        Self {
            label: style(Some(Color::Gray), Modifier::empty()),
            muted: style(Some(Color::Gray), Modifier::DIM),
            reload: style(Some(Color::Yellow), Modifier::empty()),
            failed: style(Some(Color::Red), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToastStyles {
    pub normal: StyleSetting,
    pub info: StyleSetting,
    pub success: StyleSetting,
    pub warning: StyleSetting,
    pub error: StyleSetting,
    pub host: StyleSetting,
}

impl Default for ToastStyles {
    fn default() -> Self {
        Self {
            normal: style(Some(Color::DarkGray), Modifier::ITALIC),
            info: style(Some(Color::Cyan), Modifier::empty()),
            success: style(Some(Color::Green), Modifier::empty()),
            warning: style(Some(Color::Yellow), Modifier::empty()),
            error: style(Some(Color::Red), Modifier::BOLD),
            host: style(Some(Color::Blue), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreviewStyles {
    pub banner: StyleSetting,
    pub error: StyleSetting,
    pub muted: StyleSetting,
    pub heading: StyleSetting,
    pub dep_prefix: StyleSetting,
}

impl Default for PreviewStyles {
    fn default() -> Self {
        Self {
            banner: style(Some(Color::Magenta), Modifier::BOLD),
            error: style(Some(Color::Red), Modifier::empty()),
            muted: style(Some(Color::DarkGray), Modifier::empty()),
            heading: style(Some(Color::Cyan), Modifier::BOLD),
            dep_prefix: style(Some(Color::DarkGray), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OverlayStyles {
    pub header: StyleSetting,
    pub accent: StyleSetting,
    pub hotkey: StyleSetting,
    pub action_key: StyleSetting,
    pub preset: StyleSetting,
    pub selection: StyleSetting,
    pub selected: StyleSetting,
    pub item: StyleSetting,
    pub danger: StyleSetting,
    pub success: StyleSetting,
    pub muted: StyleSetting,
}

impl Default for OverlayStyles {
    fn default() -> Self {
        Self {
            header: style(Some(Color::Cyan), Modifier::BOLD),
            accent: style(Some(Color::Cyan), Modifier::empty()),
            hotkey: style(Some(Color::Yellow), Modifier::BOLD),
            action_key: style(Some(Color::LightRed), Modifier::empty()),
            preset: style(Some(Color::Yellow), Modifier::empty()),
            selection: style_bg(Some(Color::White), Some(Color::DarkGray), Modifier::BOLD),
            selected: style(Some(Color::Cyan), Modifier::REVERSED | Modifier::BOLD),
            item: style(Some(Color::Gray), Modifier::empty()),
            danger: style(Some(Color::Red), Modifier::empty()),
            success: style(Some(Color::Green), Modifier::empty()),
            muted: style(Some(Color::DarkGray), Modifier::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyleConfig {
    pub states: UnitStateStyles,
    pub scopes: ScopeStyles,
    pub kinds: KindStyles,
    pub columns: ColumnStyles,
    pub status: StatusStyles,
    pub footer: FooterStyles,
    pub toast: ToastStyles,
    pub preview: PreviewStyles,
    pub ini: IniStyles,
    pub overlay: OverlayStyles,
    pub remote_border: StyleSetting,
}

impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            states: UnitStateStyles::default(),
            scopes: ScopeStyles::default(),
            kinds: KindStyles::default(),
            columns: ColumnStyles::default(),
            status: StatusStyles::default(),
            footer: FooterStyles::default(),
            toast: ToastStyles::default(),
            preview: PreviewStyles::default(),
            ini: IniStyles::default(),
            overlay: OverlayStyles::default(),
            remote_border: style(Some(Color::LightMagenta), Modifier::empty()),
        }
    }
}
