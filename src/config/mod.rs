use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub mod mm_config;
pub use mm_config::*;
pub mod styles;
pub use styles::*;

pub const CONFIG_TOML: &str = include_str!("../../assets/config/config.toml");
pub const DEV_CONFIG_TOML: &str = include_str!("../../assets/config/dev.toml");

#[cfg(debug_assertions)]
pub const DEFAULT_CONFIG: &str = DEV_CONFIG_TOML;
#[cfg(not(debug_assertions))]
pub const DEFAULT_CONFIG: &str = CONFIG_TOML;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum DefaultScope {
    #[default]
    All,
    System,
    User,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum DefaultSort {
    #[default]
    Kind,
    State,
    Alpha,
    Scope,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AuthMode {
    #[default]
    Auto,
    Polkit,
    Sudo,
    None,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RemoteEscalate {
    Never,
    #[default]
    Ask,
    Auto,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum LogOrder {
    #[default]
    Newest,
    Oldest,
    Follow,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum DefaultBoot {
    #[default]
    All,
    Current,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum DefaultPriority {
    #[default]
    All,
    Warning,
    Err,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum DefaultPreview {
    Unit,
    #[default]
    Status,
    Logs,
    Deps,
    Props,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum LogColorLevel {
    #[default]
    Systemd,
    None,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum FooterMode {
    #[default]
    Full,
    Compact,
    Hidden,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum StateDisplay {
    #[default]
    Column,
    Color,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnitsConfig {
    pub default_scope: DefaultScope,
    pub default_types: Vec<String>,
    pub trim_extension: bool,
    pub show_templates: bool,
    pub show_not_found: bool,
    pub default_sort: DefaultSort,
    pub auto_daemon_reload: bool,
    pub verify_after_edit: bool,
}

impl Default for UnitsConfig {
    fn default() -> Self {
        Self {
            default_scope: DefaultScope::All,
            default_types: ["service", "timer", "socket", "path", "mount"]
                .into_iter()
                .map(String::from)
                .collect(),
            trim_extension: true,
            show_templates: false,
            show_not_found: false,
            default_sort: DefaultSort::Kind,
            auto_daemon_reload: true,
            verify_after_edit: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    pub mode: AuthMode,
    pub escalate_cmd: Vec<String>,
    pub remote_escalate: RemoteEscalate,
    pub confirm_destructive: bool,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::Auto,
            escalate_cmd: vec!["sudo".to_string()],
            remote_escalate: RemoteEscalate::Ask,
            confirm_destructive: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogsConfig {
    pub initial_lines: usize,
    pub order: LogOrder,
    pub default_boot: DefaultBoot,
    pub default_priority: DefaultPriority,
    pub color_level: LogColorLevel,
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            initial_lines: 0,
            order: LogOrder::Newest,
            default_boot: DefaultBoot::All,
            default_priority: DefaultPriority::All,
            color_level: LogColorLevel::Systemd,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    pub default_preview: DefaultPreview,
    pub footer_mode: FooterMode,
    pub state_display: StateDisplay,
    pub refresh_interval_secs: u64,
    pub use_dbus_signals: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            default_preview: DefaultPreview::Status,
            footer_mode: FooterMode::Full,
            state_display: StateDisplay::Column,
            refresh_interval_secs: 10,
            use_dbus_signals: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PagerConfig {
    pub follow: bool,
    pub wrap: bool,
    pub line_numbers: bool,
    pub smart_case: bool,
    pub copy_on_select: bool,
    pub mouse_horizontal_scroll: bool,
}

impl Default for PagerConfig {
    fn default() -> Self {
        Self {
            follow: false,
            wrap: true,
            line_numbers: false,
            smart_case: true,
            copy_on_select: false,
            mouse_horizontal_scroll: true,
        }
    }
}

pub type AliasMap = IndexMap<String, Vec<String>>;

pub fn default_aliases() -> AliasMap {
    let mut map = AliasMap::new();
    let defaults: &[(&str, &[&str])] = &[
        ("up", &["enable", "--now"]),
        ("down", &["disable", "--now"]),
        ("ban", &["mask", "--now"]),
        ("unban", &["unmask", "--now"]),
        ("s", &["status"]),
        ("r", &["restart"]),
        ("c", &["cat"]),
        ("ed", &["edit"]),
        ("dr", &["daemon-reload"]),
        ("ls", &["list-units"]),
        ("timers", &["list-timers"]),
        ("failed", &["list-units", "--state=failed"]),
        ("f", &["logs", "--follow"]),
        ("l", &["logs"]),
        ("lk", &["logs", "--kernel"]),
        ("err", &["logs", "--all", "--priority", "err", "--boot"]),
    ];
    for (name, expansion) in defaults {
        map.insert(
            (*name).to_string(),
            expansion.iter().map(|s| (*s).to_string()).collect(),
        );
    }
    map
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub units: UnitsConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub logs: LogsConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub pager: PagerConfig,
    #[serde(default = "default_aliases")]
    pub aliases: AliasMap,
    #[serde(default)]
    pub styles: StyleConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        toml::from_str(DEFAULT_CONFIG)
            .expect("bundled assets/config/config.toml must parse into AppConfig")
    }
}

pub fn load_config(path: &std::path::Path) -> AppConfig {
    cba::bo::load_type_or_default(path, None, |s| toml::from_str(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_configs_parse() {
        let release: AppConfig =
            toml::from_str(CONFIG_TOML).expect("assets/config/config.toml must parse");
        let dev: AppConfig =
            toml::from_str(DEV_CONFIG_TOML).expect("assets/config/dev.toml must parse");

        assert!(!release.aliases.is_empty());
        assert_eq!(release.aliases["up"], ["enable", "--now"]);
        assert!(dev.units.trim_extension);
        assert_eq!(release.ui.state_display, StateDisplay::Column);
        assert_eq!(dev.ui.state_display, StateDisplay::Column);
        assert_eq!(release.ui.default_preview, DefaultPreview::Status);
        assert_eq!(dev.logs.color_level, LogColorLevel::Systemd);

        let color: AppConfig = toml::from_str("[ui]\nstate_display = \"color\"\n")
            .expect("state_display = color must parse");
        assert_eq!(color.ui.state_display, StateDisplay::Color);

        let mm: MMConfig =
            toml::from_str(DEFAULT_MM_CONFIG).expect("assets/config/mm.toml must parse");
        let mm_dev: MMConfig =
            toml::from_str(DEFAULT_MM_DEV_CONFIG).expect("assets/config/mm.dev.toml must parse");

        assert!(mm.render.results.multi);
        assert!(mm.render.results.right_align_last);
        assert_eq!(mm.render.results.width_overrides, [4, 0, 0, 0]);
        assert!(mm_dev.render.results.multi);
        assert!(mm_dev.render.results.right_align_last);
        assert_eq!(mm_dev.render.results.width_overrides, [4, 0, 0, 0]);

        let normalized = mm.normalized(StateDisplay::Column);
        assert!(normalized.render.results.hidden_columns.contains(0));
        assert!(!normalized.render.results.hidden_columns.contains(2));
        assert!(normalized.render.results.hidden_columns.contains(3));
        // Scope (width 4) and desc are hidden, leaving unit + type auto-sized.
        assert_eq!(normalized.render.results.width_overrides, [0, 0]);
    }
}
